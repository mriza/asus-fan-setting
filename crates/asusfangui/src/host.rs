//! Lightweight Host/Tray process managing single-instance ownership, SNI/DBusMenu tray,
//! sysfs telemetry, quick-mode dispatch, and on-demand UI child lifecycle.

use std::env;
use std::io;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use asus_fan_core::controller::{FanController, StatusPayload};
use asus_fan_core::event_log::{LogEntry, MAX_LOG_ENTRIES};
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::state::{StateStore, DEFAULT_STATE_DIR};

use crate::backend::{
    format_command_error, installed_icon_path, load_app_icon_bytes, run_privileged_cmd,
};
use crate::ipc::{
    read_ipc_line_bounded, write_ipc_message, HostToUi, InitialView, UiToHost, MAX_IPC_LINE_BYTES,
};
use crate::logs_model::latest_alert_level;
use crate::settings_store::{
    load_settings, resolve_settings_path, MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS,
};
use crate::tray::{probe_or_present_existing_instance, start_tray_or_present, StartupOutcome};
use crate::tray_model::{TrayCommand, TraySnapshot};

const WATCHER_LOST_GRACE: Duration = Duration::from_secs(10);
const CHILD_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
const UPDATE_HANDOFF_TIMEOUT: Duration = Duration::from_secs(2);
const CHILD_REAP_POLL: Duration = Duration::from_millis(200);
const IDLE_POLL: Duration = Duration::from_secs(1);
const EXIT_WAIT_SLICE: Duration = Duration::from_millis(25);

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_stop_signal(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::Release);
}

fn install_signal_handlers() {
    STOP_REQUESTED.store(false, Ordering::Release);
    // SAFETY: `sigaction` is initialized to zero, `sa_sigaction` points to an
    // async-signal-safe function that only performs a lock-free atomic store.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_stop_signal as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = 0;
        let _ = libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        let _ = libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

/// Decide whether the Host process must exit after the UI child terminates.
pub(crate) fn should_exit_host_after_child_exit(
    quit_requested: bool,
    minimize_to_tray: bool,
    tray_available: bool,
) -> bool {
    quit_requested || !minimize_to_tray || !tray_available
}

/// Decide whether the `WatcherLost` grace period has expired with no active UI or tray.
fn should_reopen_after_watcher_lost(
    deadline: Option<Instant>,
    now: Instant,
    child_running: bool,
    tray_available: bool,
) -> bool {
    !child_running && !tray_available && deadline.is_some_and(|d| now >= d)
}

/// Decide whether the main UI window should be opened immediately on Host startup.
fn should_open_main_at_startup(minimized: bool, available_at_start: bool) -> bool {
    !(minimized && available_at_start)
}

/// Decide whether an IPC event belongs to the currently active UI child.
fn is_active_child_event(active_id: Option<u64>, event_id: u64) -> bool {
    active_id == Some(event_id)
}

/// Format GPU temperatures cleanly, preserving battery-safe sleeping state copy.
fn format_gpu_label(temps: &Temperatures) -> String {
    match (temps.dgpu_c, temps.igpu_c, temps.dgpu_state.as_str()) {
        (Some(dgpu), Some(igpu), _) => format!("{dgpu:.1}°C (dGPU) · iGPU {igpu:.1}°C"),
        (Some(dgpu), None, _) => format!("{dgpu:.1}°C (dGPU)"),
        (None, Some(igpu), "suspended") => format!("Sleeping (iGPU {igpu:.1}°C)"),
        (None, None, "suspended") => "Sleeping".to_string(),
        (None, Some(igpu), _) => format!("{igpu:.1}°C (iGPU)"),
        (None, None, _) => "N/A".to_string(),
    }
}

fn create_controller() -> FanController {
    let state_dir = env::var("ASUS_FAN_STATE_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR));
    FanController::new(StateStore::new(state_dir), false)
}

fn build_snapshot(status: &StatusPayload, log_entries: &[LogEntry], busy: bool) -> TraySnapshot {
    TraySnapshot {
        initialized: status.initialized,
        user_mode: status.user_mode.clone(),
        effective_profile: status.effective_profile.clone(),
        system_power_mode: status.system_power_mode.clone(),
        cpu_temp_c: status.temperatures.cpu_c.map(|t| t.round() as i32),
        cpu_rpm: status.fan_rpm.get("cpu").copied().flatten(),
        gpu_label: format_gpu_label(&status.temperatures),
        gpu_rpm: status.fan_rpm.get("gpu").copied().flatten(),
        alert_level: latest_alert_level(log_entries),
        busy,
    }
}

enum TelemetrySignal {
    Refresh,
    Stop,
}

struct ModeBusyGuard {
    busy: Arc<AtomicBool>,
    telemetry_tx: mpsc::Sender<TelemetrySignal>,
}

impl Drop for ModeBusyGuard {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
        let _ = self.telemetry_tx.send(TelemetrySignal::Refresh);
    }
}

enum HostEvent {
    Tray(TrayCommand),
    TrayDisconnected,
    FromUi {
        child_id: u64,
        msg: UiToHost,
    },
    ChildStdoutClosed {
        child_id: u64,
    },
    ModeApplyDone {
        mode: String,
        result: Result<String, String>,
    },
}

struct UiChild {
    id: u64,
    child: Child,
    stdin: ChildStdin,
    _reader_thread: Option<JoinHandle<()>>,
}

impl UiChild {
    fn send(&mut self, msg: &HostToUi) -> io::Result<()> {
        write_ipc_message(&mut self.stdin, msg)
    }

    fn has_exited(&mut self) -> bool {
        match self.child.try_wait() {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(err) => {
                eprintln!("asusfangui: failed to check UI child status: {err}");
                false
            }
        }
    }

    fn wait_bounded(&mut self, timeout: Duration, kill_if_stuck: bool) {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(EXIT_WAIT_SLICE);
                }
                Err(err) => {
                    eprintln!("asusfangui: failed while waiting for UI child: {err}");
                    return;
                }
            }
        }
        if kill_if_stuck {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn spawn_ui_child(
    child_id: u64,
    view: InitialView,
    events_tx: mpsc::Sender<HostEvent>,
    tray_available: bool,
) -> io::Result<UiChild> {
    let exe = env::current_exe()?;
    let mut child = Command::new(exe)
        .arg(format!("--ui-window={}", view.to_cli_arg()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "missing UI child stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "missing UI child stdout"))?;

    let reader_thread = thread::Builder::new()
        .name("asusfan-host-child-ipc".to_string())
        .spawn(move || {
            let mut reader = io::BufReader::new(stdout);
            loop {
                let line = match read_ipc_line_bounded(&mut reader, MAX_IPC_LINE_BYTES) {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("asusfangui: stopping UI child IPC reader after error: {err}");
                        break;
                    }
                };
                if line.trim().is_empty() {
                    continue;
                }
                let msg = match serde_json::from_str::<UiToHost>(&line) {
                    Ok(parsed) => parsed,
                    Err(err) => {
                        eprintln!("asusfangui: ignoring malformed UI message: {err}");
                        continue;
                    }
                };
                if events_tx.send(HostEvent::FromUi { child_id, msg }).is_err() {
                    return;
                }
            }
            let _ = events_tx.send(HostEvent::ChildStdoutClosed { child_id });
        })
        .ok();

    let mut ui_child = UiChild {
        id: child_id,
        child,
        stdin,
        _reader_thread: reader_thread,
    };
    if let Err(err) = ui_child.send(&HostToUi::TrayAvailability {
        available: tray_available,
    }) {
        eprintln!("asusfangui: failed to send initial tray availability: {err}");
    }
    Ok(ui_child)
}

fn reap_if_exited(ui_child: &mut Option<UiChild>) -> bool {
    if ui_child.as_mut().is_some_and(UiChild::has_exited) {
        *ui_child = None;
        return true;
    }
    false
}

fn send_or_spawn_child(
    ui_child: &mut Option<UiChild>,
    next_child_id: &mut u64,
    events_tx: &mpsc::Sender<HostEvent>,
    tray_available: bool,
    existing_msg: HostToUi,
    spawn_view: InitialView,
    after_spawn_msg: Option<HostToUi>,
) -> bool {
    let _ = reap_if_exited(ui_child);
    if let Some(child) = ui_child.as_mut() {
        if child.send(&existing_msg).is_ok() {
            return true;
        }
        // Broken pipe means the child is exiting; reap briefly before replacing it.
        child.wait_bounded(Duration::from_millis(250), true);
        *ui_child = None;
    }

    let child_id = *next_child_id;
    *next_child_id = next_child_id.wrapping_add(1);
    match spawn_ui_child(child_id, spawn_view, events_tx.clone(), tray_available) {
        Ok(mut child) => {
            if let Some(msg) = after_spawn_msg {
                if let Err(err) = child.send(&msg) {
                    eprintln!("asusfangui: failed to send startup message to UI child: {err}");
                }
            }
            *ui_child = Some(child);
            true
        }
        Err(err) => {
            eprintln!("asusfangui: failed to spawn UI child for {spawn_view:?}: {err}");
            false
        }
    }
}

fn load_current_settings() -> (bool, u64) {
    let settings = resolve_settings_path()
        .as_ref()
        .map(|p| load_settings(p))
        .unwrap_or_default();
    let poll_secs = settings
        .poll_interval_secs
        .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
    (settings.minimize_to_tray, poll_secs)
}

fn stop_telemetry_thread(tx: &mpsc::Sender<TelemetrySignal>, handle: Option<JoinHandle<()>>) {
    let _ = tx.send(TelemetrySignal::Stop);
    if let Some(join_handle) = handle {
        let _ = join_handle.join();
    }
}

/// Run the lightweight tray Host process until quit, signal, or child close without tray.
pub fn run_host(minimized: bool) -> i32 {
    if probe_or_present_existing_instance(minimized) {
        return 0;
    }

    install_signal_handlers();

    let (mut minimize_to_tray, initial_poll_secs) = load_current_settings();
    let poll_interval_secs = Arc::new(AtomicU64::new(initial_poll_secs));

    let controller = create_controller();
    let initial_status = controller.status(false);
    let event_log = controller.event_log().clone();
    let initial_stamp: Option<(SystemTime, u64)> = event_log.file_stamp();
    let initial_logs = event_log.read_recent(MAX_LOG_ENTRIES);

    let initialized = Arc::new(AtomicBool::new(initial_status.initialized));
    let mode_busy = Arc::new(AtomicBool::new(false));
    let initial_snapshot = build_snapshot(&initial_status, &initial_logs, false);

    let icon_png = load_app_icon_bytes();
    let icon_theme_path = installed_icon_path()
        .and_then(|p| p.parent().map(Into::into))
        .filter(|d: &PathBuf| d.is_dir());

    let (tray, tray_commands, available_at_start) =
        match start_tray_or_present(initial_snapshot, icon_png, icon_theme_path, minimized) {
            StartupOutcome::AlreadyRunning => return 0,
            StartupOutcome::Started {
                tray,
                commands,
                available_at_start,
            } => (Arc::new(tray), commands, available_at_start),
        };

    let (events_tx, events_rx) = mpsc::channel::<HostEvent>();
    let tray_fwd_tx = events_tx.clone();
    let _tray_fwd_thread = thread::Builder::new()
        .name("asusfan-host-tray-fwd".to_string())
        .spawn(move || {
            while let Ok(cmd) = tray_commands.recv() {
                if tray_fwd_tx.send(HostEvent::Tray(cmd)).is_err() {
                    return;
                }
            }
            let _ = tray_fwd_tx.send(HostEvent::TrayDisconnected);
        })
        .ok();

    let (telemetry_tx, telemetry_rx) = mpsc::channel::<TelemetrySignal>();
    let tray_for_telemetry = Arc::clone(&tray);
    let poll_secs_for_telemetry = Arc::clone(&poll_interval_secs);
    let initialized_for_telemetry = Arc::clone(&initialized);
    let mode_busy_for_telemetry = Arc::clone(&mode_busy);
    let telemetry_thread = thread::Builder::new()
        .name("asusfan-host-telemetry".to_string())
        .spawn(move || {
            let poller = create_controller();
            let log = poller.event_log().clone();
            let mut last_stamp = initial_stamp;
            let mut cached_logs = initial_logs;
            loop {
                let target = Duration::from_secs(
                    poll_secs_for_telemetry
                        .load(Ordering::Relaxed)
                        .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS),
                );
                match telemetry_rx.recv_timeout(target) {
                    Ok(TelemetrySignal::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Ok(TelemetrySignal::Refresh) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                let status = poller.status(false);
                initialized_for_telemetry.store(status.initialized, Ordering::Release);
                let stamp = log.file_stamp();
                if stamp != last_stamp {
                    last_stamp = stamp;
                    cached_logs = log.read_recent(MAX_LOG_ENTRIES);
                }
                let busy = mode_busy_for_telemetry.load(Ordering::Acquire);
                tray_for_telemetry.update_snapshot(build_snapshot(&status, &cached_logs, busy));
            }
        })
        .ok();

    let mut ui_child: Option<UiChild> = None;
    let mut next_child_id: u64 = 1;
    let mut tray_disconnected = false;
    let mut watcher_lost_deadline: Option<Instant> = None;

    if should_open_main_at_startup(minimized, available_at_start) {
        let child_id = next_child_id;
        next_child_id = next_child_id.wrapping_add(1);
        match spawn_ui_child(
            child_id,
            InitialView::Main,
            events_tx.clone(),
            tray.is_available(),
        ) {
            Ok(child) => ui_child = Some(child),
            Err(err) => {
                eprintln!("asusfangui: failed to spawn initial main UI child: {err}");
                if !tray.is_available() {
                    tray.shutdown();
                    stop_telemetry_thread(&telemetry_tx, telemetry_thread);
                    return 1;
                }
            }
        }
    }

    loop {
        if STOP_REQUESTED.load(Ordering::Acquire) {
            if let Some(child) = ui_child.as_mut() {
                let _ = child.send(&HostToUi::Shutdown);
            }
            tray.shutdown();
            if let Some(mut child) = ui_child.take() {
                child.wait_bounded(CHILD_SHUTDOWN_TIMEOUT, true);
            }
            break;
        }

        if reap_if_exited(&mut ui_child)
            && should_exit_host_after_child_exit(
                false,
                minimize_to_tray,
                !tray_disconnected && tray.is_available(),
            )
        {
            tray.shutdown();
            break;
        }

        let live_tray = !tray_disconnected && tray.is_available();
        let now = Instant::now();
        if should_reopen_after_watcher_lost(
            watcher_lost_deadline,
            now,
            ui_child.is_some(),
            live_tray,
        ) {
            watcher_lost_deadline = None;
            if !send_or_spawn_child(
                &mut ui_child,
                &mut next_child_id,
                &events_tx,
                false,
                HostToUi::OpenView {
                    view: InitialView::Main,
                },
                InitialView::Main,
                None,
            ) {
                tray.shutdown();
                stop_telemetry_thread(&telemetry_tx, telemetry_thread);
                return 1;
            }
        }

        let base_wait = if ui_child.is_some() {
            CHILD_REAP_POLL
        } else {
            IDLE_POLL
        };
        let wait = watcher_lost_deadline.map_or(base_wait, |deadline| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            base_wait.min(remaining)
        });

        let event = match events_rx.recv_timeout(wait) {
            Ok(ev) => ev,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        match event {
            HostEvent::Tray(cmd) => match cmd {
                TrayCommand::ShowMainWindow => {
                    watcher_lost_deadline = None;
                    let _ = send_or_spawn_child(
                        &mut ui_child,
                        &mut next_child_id,
                        &events_tx,
                        live_tray,
                        HostToUi::OpenView {
                            view: InitialView::Main,
                        },
                        InitialView::Main,
                        None,
                    );
                }
                TrayCommand::ToggleMainWindow => {
                    watcher_lost_deadline = None;
                    let _ = send_or_spawn_child(
                        &mut ui_child,
                        &mut next_child_id,
                        &events_tx,
                        live_tray,
                        HostToUi::ToggleMainWindow,
                        InitialView::Main,
                        None,
                    );
                }
                TrayCommand::OpenSettings => {
                    watcher_lost_deadline = None;
                    let _ = send_or_spawn_child(
                        &mut ui_child,
                        &mut next_child_id,
                        &events_tx,
                        live_tray,
                        HostToUi::OpenView {
                            view: InitialView::Settings,
                        },
                        InitialView::Settings,
                        None,
                    );
                }
                TrayCommand::OpenLogs => {
                    watcher_lost_deadline = None;
                    let _ = send_or_spawn_child(
                        &mut ui_child,
                        &mut next_child_id,
                        &events_tx,
                        live_tray,
                        HostToUi::OpenView {
                            view: InitialView::Logs,
                        },
                        InitialView::Logs,
                        None,
                    );
                }
                TrayCommand::OpenCheckUpdate => {
                    watcher_lost_deadline = None;
                    let _ = send_or_spawn_child(
                        &mut ui_child,
                        &mut next_child_id,
                        &events_tx,
                        live_tray,
                        HostToUi::OpenView {
                            view: InitialView::Updates,
                        },
                        InitialView::Updates,
                        None,
                    );
                }
                TrayCommand::SelectMode(mode) => {
                    if !initialized.load(Ordering::Acquire)
                        || mode_busy.swap(true, Ordering::AcqRel)
                    {
                        continue;
                    }
                    let _ = telemetry_tx.send(TelemetrySignal::Refresh);
                    let mode_tx = events_tx.clone();
                    let mode_arg = mode.clone();
                    let busy_for_worker = Arc::clone(&mode_busy);
                    let telemetry_for_worker = telemetry_tx.clone();
                    let spawned = thread::Builder::new()
                        .name("asusfan-host-mode".to_string())
                        .spawn(move || {
                            let guard = ModeBusyGuard {
                                busy: busy_for_worker,
                                telemetry_tx: telemetry_for_worker,
                            };
                            let result = run_privileged_cmd(&["set-mode", &mode_arg]);
                            drop(guard);
                            let _ = mode_tx.send(HostEvent::ModeApplyDone {
                                mode: mode_arg,
                                result,
                            });
                        });
                    if let Err(err) = spawned {
                        mode_busy.store(false, Ordering::Release);
                        let _ = telemetry_tx.send(TelemetrySignal::Refresh);
                        let message = format!(
                            "Failed to switch mode to '{mode}': could not spawn worker: {err}"
                        );
                        let _ = send_or_spawn_child(
                            &mut ui_child,
                            &mut next_child_id,
                            &events_tx,
                            live_tray,
                            HostToUi::ExternalError {
                                message: message.clone(),
                            },
                            InitialView::Main,
                            Some(HostToUi::ExternalError { message }),
                        );
                    }
                }
                TrayCommand::WatcherLost => {
                    if let Some(child) = ui_child.as_mut() {
                        let _ = child.send(&HostToUi::TrayAvailability { available: false });
                    } else if watcher_lost_deadline.is_none() {
                        watcher_lost_deadline = Some(Instant::now() + WATCHER_LOST_GRACE);
                    }
                }
                TrayCommand::WatcherAvailable => {
                    watcher_lost_deadline = None;
                    if let Some(child) = ui_child.as_mut() {
                        let _ = child.send(&HostToUi::TrayAvailability { available: true });
                    }
                }
                TrayCommand::Quit => {
                    if let Some(child) = ui_child.as_mut() {
                        let _ = child.send(&HostToUi::Shutdown);
                    }
                    tray.shutdown();
                    if let Some(mut child) = ui_child.take() {
                        child.wait_bounded(CHILD_SHUTDOWN_TIMEOUT, true);
                    }
                    break;
                }
            },
            HostEvent::TrayDisconnected => {
                tray_disconnected = true;
                if let Some(child) = ui_child.as_mut() {
                    let _ = child.send(&HostToUi::TrayAvailability { available: false });
                } else if watcher_lost_deadline.is_none() {
                    watcher_lost_deadline = Some(Instant::now() + WATCHER_LOST_GRACE);
                }
            }
            HostEvent::ModeApplyDone { mode, result } => {
                if let Err(err) = result {
                    let message =
                        format_command_error(&format!("Failed to switch mode to '{mode}'"), &err);
                    let _ = send_or_spawn_child(
                        &mut ui_child,
                        &mut next_child_id,
                        &events_tx,
                        live_tray,
                        HostToUi::ExternalError {
                            message: message.clone(),
                        },
                        InitialView::Main,
                        Some(HostToUi::ExternalError { message }),
                    );
                }
            }
            HostEvent::FromUi { child_id, msg } => {
                if !is_active_child_event(ui_child.as_ref().map(|c| c.id), child_id) {
                    continue;
                }
                match msg {
                    UiToHost::ReloadSettings => {
                        let (next_minimize, next_poll_secs) = load_current_settings();
                        minimize_to_tray = next_minimize;
                        poll_interval_secs.store(next_poll_secs, Ordering::Relaxed);
                        let _ = telemetry_tx.send(TelemetrySignal::Refresh);
                    }
                    UiToHost::RefreshTelemetry => {
                        let _ = telemetry_tx.send(TelemetrySignal::Refresh);
                    }
                    UiToHost::PrepareForUpdate => {
                        tray.shutdown();
                        if let Some(mut child) = ui_child.take() {
                            if let Err(err) = child.send(&HostToUi::UpdateReady) {
                                eprintln!(
                                    "asusfangui: failed to send UpdateReady to UI child: {err}"
                                );
                            }
                            // Give the child time to receive UpdateReady and spawn the new binary.
                            child.wait_bounded(UPDATE_HANDOFF_TIMEOUT, false);
                        }
                        stop_telemetry_thread(&telemetry_tx, telemetry_thread);
                        return 0;
                    }
                    UiToHost::QuitApp => {
                        tray.shutdown();
                        if let Some(mut child) = ui_child.take() {
                            child.wait_bounded(CHILD_SHUTDOWN_TIMEOUT, true);
                        }
                        break;
                    }
                }
            }
            HostEvent::ChildStdoutClosed { child_id } => {
                if !is_active_child_event(ui_child.as_ref().map(|c| c.id), child_id) {
                    continue;
                }
                if let Some(mut child) = ui_child.take() {
                    child.wait_bounded(CHILD_SHUTDOWN_TIMEOUT, false);
                    if !child.has_exited() {
                        ui_child = Some(child);
                        continue;
                    }
                }
                if should_exit_host_after_child_exit(
                    false,
                    minimize_to_tray,
                    !tray_disconnected && tray.is_available(),
                ) {
                    tray.shutdown();
                    break;
                }
            }
        }
    }

    stop_telemetry_thread(&telemetry_tx, telemetry_thread);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use asus_fan_core::sensors::Temperatures;
    use std::time::{Duration, Instant};

    #[test]
    fn should_exit_host_after_child_exit_matrix() {
        // Explicit quit always exits the host.
        assert!(should_exit_host_after_child_exit(true, true, true));
        assert!(should_exit_host_after_child_exit(true, true, false));
        assert!(should_exit_host_after_child_exit(true, false, true));
        assert!(should_exit_host_after_child_exit(true, false, false));

        // Disabling minimize-to-tray exits when the child closes.
        assert!(should_exit_host_after_child_exit(false, false, true));
        assert!(should_exit_host_after_child_exit(false, false, false));

        // Losing the tray host exits when the child closes to avoid an invisible orphan.
        assert!(should_exit_host_after_child_exit(false, true, false));

        // Stay resident in the tray only when not quitting, minimized enabled, and tray live.
        assert!(!should_exit_host_after_child_exit(false, true, true));
    }

    #[test]
    fn should_reopen_after_watcher_lost_enforces_grace_and_idle_state() {
        let now = Instant::now();
        let past = now - Duration::from_secs(1);
        let future = now + Duration::from_secs(1);

        assert!(!should_reopen_after_watcher_lost(None, now, false, false));
        assert!(!should_reopen_after_watcher_lost(
            Some(future),
            now,
            false,
            false
        ));
        assert!(!should_reopen_after_watcher_lost(
            Some(past),
            now,
            true,
            false
        ));
        assert!(!should_reopen_after_watcher_lost(
            Some(past),
            now,
            false,
            true
        ));
        assert!(should_reopen_after_watcher_lost(
            Some(past),
            now,
            false,
            false
        ));
        assert!(should_reopen_after_watcher_lost(
            Some(now),
            now,
            false,
            false
        ));
    }

    #[test]
    fn should_open_main_at_startup_covers_all_combinations() {
        assert!(should_open_main_at_startup(false, true));
        assert!(should_open_main_at_startup(false, false));
        assert!(should_open_main_at_startup(true, false));
        assert!(!should_open_main_at_startup(true, true));
    }

    #[test]
    fn is_active_child_event_rejects_stale_or_missing_child_id() {
        assert!(is_active_child_event(Some(7), 7));
        assert!(!is_active_child_event(Some(8), 7));
        assert!(!is_active_child_event(None, 7));
    }

    #[test]
    fn format_gpu_label_handles_suspended_and_active_states() {
        assert_eq!(
            format_gpu_label(&Temperatures {
                cpu_c: Some(50.0),
                dgpu_c: Some(61.5),
                igpu_c: Some(45.2),
                dgpu_state: "active".to_string(),
            }),
            "61.5°C (dGPU) · iGPU 45.2°C"
        );
        assert_eq!(
            format_gpu_label(&Temperatures {
                cpu_c: None,
                dgpu_c: Some(58.0),
                igpu_c: None,
                dgpu_state: "active".to_string(),
            }),
            "58.0°C (dGPU)"
        );
        assert_eq!(
            format_gpu_label(&Temperatures {
                cpu_c: None,
                dgpu_c: None,
                igpu_c: Some(40.0),
                dgpu_state: "suspended".to_string(),
            }),
            "Sleeping (iGPU 40.0°C)"
        );
        assert_eq!(
            format_gpu_label(&Temperatures {
                cpu_c: None,
                dgpu_c: None,
                igpu_c: None,
                dgpu_state: "suspended".to_string(),
            }),
            "Sleeping"
        );
        assert_eq!(
            format_gpu_label(&Temperatures {
                cpu_c: None,
                dgpu_c: None,
                igpu_c: Some(42.0),
                dgpu_state: "unknown".to_string(),
            }),
            "42.0°C (iGPU)"
        );
        assert_eq!(
            format_gpu_label(&Temperatures {
                cpu_c: None,
                dgpu_c: None,
                igpu_c: None,
                dgpu_state: "unknown".to_string(),
            }),
            "N/A"
        );
    }
}
