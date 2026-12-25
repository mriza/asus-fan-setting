//! Application state, pure view-model helpers, telemetry polling, and privileged command dispatch.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use asus_fan_core::controller::{FanController, StatusPayload};
use asus_fan_core::event_log::{EventLog, LogEntry, MAX_LOG_ENTRIES};
use asus_fan_core::power_mode::resolve_target_profile;
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::state::{StateStore, DEFAULT_STATE_DIR};
use asus_fan_core::updater::{check_latest_release, SelfUpdateResult};
use asus_fan_core::APP_VERSION;
use gpui::{
    px, size, AppContext, Bounds, Context, FocusHandle, Image, ImageFormat, TitlebarOptions,
    WindowBounds, WindowHandle, WindowOptions,
};

use crate::logs_model::{latest_alert_level, LogFilter};
use crate::logs_view::LogsView;
use crate::settings_store::{
    load_settings, resolve_settings_path, MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS,
};
use crate::settings_view::SettingsView;
use crate::tray::TrayHandle;
use crate::tray_model::{should_minimize_on_close, TrayCommand, TraySnapshot};
use crate::update_modal::{UpdateAction, UpdateEvent, UpdateModalState};
use crate::views::MainWindowView;

pub const WINDOW_TITLE: &str = "ASUS Fan Curve Switcher";
pub const WINDOW_WIDTH_PX: f32 = 500.0;
pub const WINDOW_MIN_HEIGHT_PX: f32 = 360.0;
pub const WINDOW_INITIAL_HEIGHT_PX: f32 = 440.0;
pub const SETTINGS_WINDOW_TITLE: &str = "Settings — ASUS Fan Curve Switcher";
pub const SETTINGS_WINDOW_WIDTH_PX: f32 = 660.0;
pub const SETTINGS_WINDOW_HEIGHT_PX: f32 = 600.0;
pub const LOGS_WINDOW_TITLE: &str = "Logs — ASUS Fan Curve Switcher";
pub const LOGS_WINDOW_WIDTH_PX: f32 = 640.0;
pub const LOGS_WINDOW_HEIGHT_PX: f32 = 480.0;
const DEFAULT_CTL_BIN: &str = "/usr/local/bin/asusfanctl";
const POLL_SLEEP_SLICE: Duration = Duration::from_millis(100);
const CHANNEL_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const TRAY_COMMAND_INTERVAL: Duration = Duration::from_millis(150);
const WATCHER_LOST_GRACE: Duration = Duration::from_secs(10);

const BUNDLED_ICON_PNG: &[u8] = include_bytes!("../../../assets/asus-rog.png");

/// Top-level 3-mode radio selection for the compact main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainModeChoice {
    Factory,
    Auto,
    Manual,
}

/// Ordered manual profile options for the Manual mode dropdown.
pub const MANUAL_PROFILE_OPTIONS: [(&str, &str); 5] = [
    ("quiet", "Quiet"),
    ("balanced", "Balanced"),
    ("performance", "Performance"),
    ("user1", "User 1 (Custom)"),
    ("user2", "User 2 (Custom)"),
];

fn normalize_manual_profile(profile: &str) -> String {
    if MANUAL_PROFILE_OPTIONS.iter().any(|(id, _)| *id == profile) {
        profile.to_string()
    } else {
        "balanced".to_string()
    }
}

/// Map a backend `user_mode` string into the 3-mode radio choice plus selected manual profile.
pub fn split_user_mode(user_mode: Option<&str>, current_manual: &str) -> (MainModeChoice, String) {
    match user_mode {
        Some("auto") => (
            MainModeChoice::Auto,
            normalize_manual_profile(current_manual),
        ),
        Some(mode) if MANUAL_PROFILE_OPTIONS.iter().any(|(id, _)| *id == mode) => {
            (MainModeChoice::Manual, mode.to_string())
        }
        _ => (
            MainModeChoice::Factory,
            normalize_manual_profile(current_manual),
        ),
    }
}

/// Resolve the CLI mode string passed to `asusfanctl set-mode`.
pub fn effective_cli_mode(choice: MainModeChoice, manual_profile: &str) -> String {
    match choice {
        MainModeChoice::Factory => "factory".to_string(),
        MainModeChoice::Auto => "auto".to_string(),
        MainModeChoice::Manual => normalize_manual_profile(manual_profile),
    }
}

/// Human-readable label for a manual profile identifier.
pub fn manual_profile_label(id: &str) -> &'static str {
    MANUAL_PROFILE_OPTIONS
        .iter()
        .find(|(opt_id, _)| *opt_id == id)
        .map(|(_, label)| *label)
        .unwrap_or("Balanced")
}

/// Ordered list of the 5 user modes and their literal GPUI labels.
pub const MODE_OPTIONS: [(&str, &str); 5] = [
    ("factory", "Factory Default — Original hardware fan curve"),
    (
        "auto",
        "Auto — Follow system Power Mode (Power Save → Quiet)",
    ),
    ("quiet", "Quiet — Manual lock (low noise)"),
    ("balanced", "Balanced — Manual lock (cool & smooth)"),
    ("performance", "Performance — Manual lock (maximum cooling)"),
];

/// Format GPU temperatures cleanly, preserving battery-safe sleeping state copy.
pub fn format_gpu_temp(temps: &Temperatures) -> String {
    match (temps.dgpu_c, temps.igpu_c, temps.dgpu_state.as_str()) {
        (Some(dgpu), Some(igpu), _) => format!("{dgpu:.1}°C (dGPU) · iGPU {igpu:.1}°C"),
        (Some(dgpu), None, _) => format!("{dgpu:.1}°C (dGPU)"),
        (None, Some(igpu), "suspended") => format!("Sleeping (iGPU {igpu:.1}°C)"),
        (None, None, "suspended") => "Sleeping".to_string(),
        (None, Some(igpu), _) => format!("{igpu:.1}°C (iGPU)"),
        (None, None, _) => "N/A".to_string(),
    }
}

/// Short human-readable label for a fan channel name.
fn channel_short_label(channel: &str) -> String {
    match channel {
        "pwm1" => "CPU".to_string(),
        "pwm2" => "GPU".to_string(),
        "pwm3" => "Mid".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

/// Column header for a fan channel in the curve preview table.
pub fn channel_header(channel: &str) -> String {
    format!("{} ({channel})", channel_short_label(channel))
}

/// Build the title, column headers, and cell rows for the curve preview table.
pub fn build_curve_preview_rows(
    status: &StatusPayload,
    selected_mode: &str,
) -> (String, Vec<String>, Vec<Vec<String>>) {
    let profile_name = resolve_target_profile(selected_mode, &status.system_power_mode)
        .unwrap_or_else(|_| "factory".to_string());

    let Some(curves) = status.curves.as_ref() else {
        return (
            format!("Curve Preview — {profile_name}:"),
            Vec::new(),
            Vec::new(),
        );
    };
    let Some(profile_curves) = curves.get(&profile_name) else {
        return (
            format!("Curve Preview — {profile_name}:"),
            Vec::new(),
            Vec::new(),
        );
    };

    let channels: Vec<String> = if !status.channels.is_empty() {
        status.channels.clone()
    } else {
        profile_curves.keys().cloned().collect()
    };
    if channels.is_empty() {
        return (
            format!("Curve Preview — {profile_name}:"),
            Vec::new(),
            Vec::new(),
        );
    }

    let summary = channels
        .iter()
        .map(|ch| channel_short_label(ch))
        .collect::<Vec<_>>()
        .join(" / ");
    let title = format!("Curve Preview — {profile_name} ({summary}):");

    let mut headers = Vec::with_capacity(channels.len() + 1);
    headers.push("Temp".to_string());
    for ch in &channels {
        headers.push(channel_header(ch));
    }

    let channel_lists: Vec<&[asus_fan_core::controller::CurvePointJson]> = channels
        .iter()
        .map(|ch| profile_curves.get(ch).map(Vec::as_slice).unwrap_or(&[]))
        .collect();

    let row_count = channel_lists
        .iter()
        .map(|list| list.len())
        .min()
        .unwrap_or(0)
        .min(8);

    let mut rows = Vec::with_capacity(row_count);
    for idx in 0..row_count {
        let mut row = Vec::with_capacity(channels.len() + 1);
        row.push(format!("{}°C", channel_lists[0][idx].temp_c));
        for list in &channel_lists {
            row.push(format!("{}%", list[idx].pct));
        }
        rows.push(row);
    }

    (title, headers, rows)
}

fn split_command_tokens(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for ch in raw.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escape = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Build the `sudo -n` command vector with an explicit `ASUS_FAN_CTL_CMD` override value.
pub fn build_privileged_cmd_with_override(
    args: &[&str],
    override_cmd: Option<&str>,
) -> Vec<String> {
    let base_cmd = override_cmd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(split_command_tokens)
        .filter(|tokens| !tokens.is_empty())
        .unwrap_or_else(|| vec![DEFAULT_CTL_BIN.to_string()]);

    let mut cmd = Vec::with_capacity(2 + base_cmd.len() + args.len());
    cmd.push("sudo".to_string());
    cmd.push("-n".to_string());
    cmd.extend(base_cmd);
    cmd.extend(args.iter().map(|s| s.to_string()));
    cmd
}

/// Build the `sudo -n` command vector, honoring `ASUS_FAN_CTL_CMD` when set.
pub fn build_privileged_cmd(args: &[&str]) -> Vec<String> {
    let override_cmd = env::var("ASUS_FAN_CTL_CMD").ok();
    build_privileged_cmd_with_override(args, override_cmd.as_deref())
}

fn user_home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn installed_gui_path() -> Option<PathBuf> {
    user_home_dir().map(|h| h.join(".local/bin/asusfangui"))
}

pub fn installed_icon_path() -> Option<PathBuf> {
    user_home_dir().map(|h| h.join(".local/share/icons/hicolor/128x128/apps/asusfangui.png"))
}

/// Load the app icon from `~/.local/share/icons/...` or fall back to the embedded PNG.
pub fn load_app_icon_bytes() -> Vec<u8> {
    if let Some(path) = installed_icon_path() {
        if let Ok(bytes) = fs::read(path) {
            if !bytes.is_empty() {
                return bytes;
            }
        }
    }
    BUNDLED_ICON_PNG.to_vec()
}

/// Spawn `~/.local/bin/asusfangui` detached in a new session (`setsid`) with null stdio.
fn spawn_detached_self() -> Result<(), io::Error> {
    let target = installed_gui_path()
        .filter(|p| p.is_file())
        .or_else(|| env::current_exe().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not resolve asusfangui binary path for restart",
            )
        })?;

    let mut cmd = Command::new(target);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // SAFETY: `setsid()` is async-signal-safe and detaches the child into its own session.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    cmd.spawn().map(|_| ())
}

fn format_output_result(output: std::process::Output) -> Result<String, String> {
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if output.status.success() {
        return Ok(stdout);
    }

    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", output.status)
    };
    Err(detail)
}

pub(crate) fn run_privileged_cmd(args: &[&str]) -> Result<String, String> {
    let cmd_vec = build_privileged_cmd(args);
    let output = Command::new(&cmd_vec[0])
        .args(&cmd_vec[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("Failed to launch {}: {err}", cmd_vec.join(" ")))?;

    format_output_result(output)
}

/// Run a privileged `asusfanctl` subcommand, feeding `stdin_payload` and closing stdin.
pub fn run_privileged_cmd_with_stdin(
    args: &[&str],
    stdin_payload: &[u8],
) -> Result<String, String> {
    let cmd_vec = build_privileged_cmd(args);
    let mut child = Command::new(&cmd_vec[0])
        .args(&cmd_vec[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Failed to launch {}: {err}", cmd_vec.join(" ")))?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(err) = stdin.write_all(stdin_payload) {
            if err.kind() != io::ErrorKind::BrokenPipe {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "Failed to write stdin for {}: {err}",
                    cmd_vec.join(" ")
                ));
            }
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|err| format!("Failed waiting for {}: {err}", cmd_vec.join(" ")))?;

    format_output_result(output)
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

pub(crate) fn format_command_error(prefix: &str, raw: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
        if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
            return format!("{prefix}: {msg}");
        }
    }
    format!("{prefix}: {raw}")
}

struct PollMessage {
    status: StatusPayload,
    log_entries: Option<Vec<LogEntry>>,
}

/// Main GPUI view state for the ASUS Fan Curve Switcher window.
pub struct FanSwitcherApp {
    pub status: StatusPayload,
    pub mode_choice: MainModeChoice,
    pub manual_profile: String,
    pub manual_dropdown_open: bool,
    pub feedback: Option<(bool, String)>,
    pub busy: bool,
    pub tools_menu_open: bool,
    pub confirm_reset_open: bool,
    pub update_modal: UpdateModalState,
    pub app_icon: Arc<Image>,
    pub focus_handle: FocusHandle,
    pub poll_interval_secs: Arc<AtomicU64>,
    pub settings_path: Option<PathBuf>,
    pub events_log_path: PathBuf,
    pub event_log: EventLog,
    pub log_entries: Vec<LogEntry>,
    pub main_window: Option<WindowHandle<MainWindowView>>,
    pub settings_window: Option<WindowHandle<SettingsView>>,
    pub logs_window: Option<WindowHandle<LogsView>>,
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    pub tray: Option<Arc<TrayHandle>>,
    main_opening: bool,
    settings_opening: bool,
    logs_opening: bool,
    quitting: bool,
    tray_disconnected: bool,
    update_check_gen: u64,
    watcher_lost_deadline: Option<Instant>,
    stop_poll: Arc<AtomicBool>,
    _poll_thread: Option<JoinHandle<()>>,
}

impl Drop for FanSwitcherApp {
    fn drop(&mut self) {
        self.stop_poll.store(true, Ordering::Relaxed);
    }
}

impl FanSwitcherApp {
    pub fn new(focus_handle: FocusHandle, cx: &mut Context<Self>) -> Self {
        let controller = create_controller();
        let initial_status = controller.status(true);
        let (mode_choice, manual_profile) =
            split_user_mode(initial_status.user_mode.as_deref(), "balanced");

        let event_log = controller.event_log().clone();
        let events_log_path = event_log.log_file();
        let initial_stamp: Option<(SystemTime, u64)> = event_log.file_stamp();
        let initial_logs = event_log.read_recent(MAX_LOG_ENTRIES);

        let settings_path = resolve_settings_path();
        let initial_settings = settings_path
            .as_ref()
            .map(|path| load_settings(path))
            .unwrap_or_default();
        let initial_poll_secs = initial_settings
            .poll_interval_secs
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        let poll_interval_secs = Arc::new(AtomicU64::new(initial_poll_secs));
        let poll_secs_for_thread = Arc::clone(&poll_interval_secs);

        let stop_poll = Arc::new(AtomicBool::new(false));
        let stop_for_thread = Arc::clone(&stop_poll);
        let event_log_for_thread = event_log.clone();
        let (tx, rx) = mpsc::channel::<PollMessage>();

        let poll_thread = thread::Builder::new()
            .name("asusfan-telemetry".to_string())
            .spawn(move || {
                let poller = create_controller();
                let mut last_stamp = initial_stamp;
                while !stop_for_thread.load(Ordering::Relaxed) {
                    let mut waited = Duration::ZERO;
                    loop {
                        if stop_for_thread.load(Ordering::Relaxed) {
                            return;
                        }
                        let target = Duration::from_secs(
                            poll_secs_for_thread
                                .load(Ordering::Relaxed)
                                .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS),
                        );
                        if waited >= target {
                            break;
                        }
                        thread::sleep(POLL_SLEEP_SLICE);
                        waited += POLL_SLEEP_SLICE;
                    }
                    if stop_for_thread.load(Ordering::Relaxed) {
                        return;
                    }
                    let snapshot = poller.status(false);
                    let stamp = event_log_for_thread.file_stamp();
                    let log_entries = if stamp != last_stamp {
                        last_stamp = stamp;
                        Some(event_log_for_thread.read_recent(MAX_LOG_ENTRIES))
                    } else {
                        None
                    };
                    if tx
                        .send(PollMessage {
                            status: snapshot,
                            log_entries,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            })
            .ok();

        cx.spawn(async move |weak, cx| loop {
            cx.background_executor().timer(CHANNEL_CHECK_INTERVAL).await;
            let mut latest_status = None;
            let mut latest_logs = None;
            let mut disconnected = false;
            loop {
                match rx.try_recv() {
                    Ok(msg) => {
                        latest_status = Some(msg.status);
                        if msg.log_entries.is_some() {
                            latest_logs = msg.log_entries;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if latest_status.is_some() || latest_logs.is_some() {
                let updated = weak.update(cx, |this, cx| {
                    if let Some(payload) = latest_status {
                        this.apply_telemetry(payload);
                    }
                    if let Some(entries) = latest_logs {
                        this.log_entries = entries;
                    }
                    this.push_tray_snapshot();
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
            if disconnected {
                break;
            }
        })
        .detach();

        let app_icon = Arc::new(Image::from_bytes(ImageFormat::Png, load_app_icon_bytes()));

        Self {
            status: initial_status,
            mode_choice,
            manual_profile,
            manual_dropdown_open: false,
            feedback: None,
            busy: false,
            tools_menu_open: false,
            confirm_reset_open: false,
            update_modal: UpdateModalState::Hidden,
            app_icon,
            focus_handle,
            poll_interval_secs,
            settings_path,
            events_log_path,
            event_log,
            log_entries: initial_logs,
            main_window: None,
            settings_window: None,
            logs_window: None,
            minimize_to_tray: initial_settings.minimize_to_tray,
            start_minimized: initial_settings.start_minimized,
            tray: None,
            main_opening: false,
            settings_opening: false,
            logs_opening: false,
            quitting: false,
            tray_disconnected: false,
            update_check_gen: 0,
            watcher_lost_deadline: None,
            stop_poll,
            _poll_thread: poll_thread,
        }
    }

    /// Build a pure snapshot of current state for the system tray tooltip and menu.
    pub fn build_tray_snapshot(&self) -> TraySnapshot {
        TraySnapshot {
            initialized: self.status.initialized,
            user_mode: self.status.user_mode.clone(),
            effective_profile: self.status.effective_profile.clone(),
            system_power_mode: self.status.system_power_mode.clone(),
            cpu_temp_c: self.status.temperatures.cpu_c.map(|t| t.round() as i32),
            cpu_rpm: self.status.fan_rpm.get("cpu").copied().flatten(),
            gpu_label: format_gpu_temp(&self.status.temperatures),
            gpu_rpm: self.status.fan_rpm.get("gpu").copied().flatten(),
            alert_level: latest_alert_level(&self.log_entries),
            busy: self.busy,
        }
    }

    fn push_tray_snapshot(&self) {
        if let Some(tray) = &self.tray {
            tray.update_snapshot(self.build_tray_snapshot());
        }
    }

    /// Return whether a `StatusNotifierWatcher` currently has this tray item registered.
    pub fn tray_available(&self) -> bool {
        !self.tray_disconnected && self.tray.as_ref().is_some_and(|t| t.is_available())
    }

    fn is_hidden_without_tray(&self) -> bool {
        !self.quitting
            && !self.tray_available()
            && self.main_window.is_none()
            && self.settings_window.is_none()
            && self.logs_window.is_none()
    }

    /// Update the in-memory `minimize_to_tray` setting.
    pub fn set_minimize_to_tray(&mut self, enabled: bool) {
        self.minimize_to_tray = enabled;
    }

    /// Update the in-memory `start_minimized` setting.
    pub fn set_start_minimized(&mut self, enabled: bool) {
        self.start_minimized = enabled;
    }

    /// Attach the tray backend handle and start polling incoming D-Bus tray commands.
    pub fn attach_tray(
        &mut self,
        tray: Arc<TrayHandle>,
        commands: mpsc::Receiver<TrayCommand>,
        cx: &mut Context<Self>,
    ) {
        self.tray = Some(tray);
        self.tray_disconnected = false;
        self.push_tray_snapshot();

        cx.spawn(async move |weak, cx| loop {
            cx.background_executor().timer(TRAY_COMMAND_INTERVAL).await;
            let mut batch = Vec::new();
            let mut disconnected = false;
            loop {
                match commands.try_recv() {
                    Ok(cmd) => batch.push(cmd),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }

            let updated = weak.update(cx, |this, cx| {
                for cmd in batch {
                    this.handle_tray_command(cmd, cx);
                }
                if disconnected {
                    this.tray_disconnected = true;
                    this.watcher_lost_deadline = None;
                    if this.is_hidden_without_tray() {
                        this.open_main_window(cx);
                    }
                    cx.notify();
                    return;
                }
                if this
                    .watcher_lost_deadline
                    .is_some_and(|d| Instant::now() >= d)
                {
                    this.watcher_lost_deadline = None;
                    if this.is_hidden_without_tray() {
                        this.open_main_window(cx);
                    }
                }
            });
            if updated.is_err() || disconnected {
                break;
            }
        })
        .detach();
    }

    fn handle_tray_command(&mut self, cmd: TrayCommand, cx: &mut Context<Self>) {
        match cmd {
            TrayCommand::ShowMainWindow => self.open_main_window(cx),
            TrayCommand::ToggleMainWindow => {
                if self.main_window.is_some() && self.tray_available() {
                    if let Some(handle) = self.main_window.take() {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    cx.notify();
                } else {
                    self.open_main_window(cx);
                }
            }
            TrayCommand::OpenSettings => self.open_settings_window(cx),
            TrayCommand::OpenLogs => self.open_logs_window(None, cx),
            TrayCommand::OpenCheckUpdate => {
                self.open_main_window(cx);
                self.open_update_check(cx);
            }
            TrayCommand::SelectMode(mode) => {
                if self.status.initialized && !self.busy {
                    self.apply_mode(mode, true, cx);
                }
            }
            TrayCommand::WatcherLost => {
                if self.main_window.is_none()
                    && self.settings_window.is_none()
                    && self.logs_window.is_none()
                {
                    self.watcher_lost_deadline = Some(Instant::now() + WATCHER_LOST_GRACE);
                }
                cx.notify();
            }
            TrayCommand::WatcherAvailable => {
                self.watcher_lost_deadline = None;
                cx.notify();
            }
            TrayCommand::Quit => self.quit_app(cx),
        }
    }

    /// Open the single-instance main switcher window, or focus it if already open.
    pub fn open_main_window(&mut self, cx: &mut Context<Self>) {
        self.watcher_lost_deadline = None;

        if let Some(handle) = self.main_window {
            let focused = handle
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    cx.activate(true);
                })
                .is_ok();
            if focused {
                cx.notify();
                return;
            }
            self.main_window = None;
        }
        if self.main_opening {
            cx.notify();
            return;
        }

        let app_entity = cx.entity().clone();
        let bounds = Bounds::centered(
            None,
            size(px(WINDOW_WIDTH_PX), px(WINDOW_INITIAL_HEIGHT_PX)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            is_resizable: false,
            window_min_size: Some(size(px(WINDOW_WIDTH_PX), px(WINDOW_MIN_HEIGHT_PX))),
            app_id: Some("asusfangui".to_string()),
            ..Default::default()
        };

        self.main_opening = true;
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let focus_handle = cx.focus_handle();
                focus_handle.focus(window, cx);
                MainWindowView::new(app_entity, focus_handle, cx)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.main_opening = false;
                if let Ok(handle) = result {
                    this.main_window = Some(handle);
                    cx.activate(true);
                } else {
                    eprintln!("failed to open main window");
                    if !this.tray_available() {
                        this.quit_app(cx);
                        return;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Respond to the main window closing: minimize to tray when permitted, else quit.
    pub fn handle_main_window_closed(&mut self, cx: &mut Context<Self>) {
        if self.quitting || !should_minimize_on_close(self.minimize_to_tray, self.tray_available())
        {
            self.quit_app(cx);
        } else {
            cx.notify();
        }
    }

    /// Respond to a secondary window closing: reopen the main window if no tray host remains
    /// and no other window is open, preventing an invisible orphan process.
    pub fn handle_secondary_window_closed(&mut self, cx: &mut Context<Self>) {
        if self.is_hidden_without_tray() {
            self.open_main_window(cx);
        }
    }

    /// Cleanly close all windows, shut down the D-Bus tray handle, and quit the app.
    pub fn quit_app(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.watcher_lost_deadline = None;

        let main_win = self.main_window.take();
        let settings_win = self.settings_window.take();
        let logs_win = self.logs_window.take();

        if let Some(handle) = main_win {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(handle) = settings_win {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(handle) = logs_win {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(tray) = &self.tray {
            tray.shutdown();
        }
        cx.quit();
    }

    /// Update the live telemetry polling interval (clamped to `1..=30` seconds).
    pub fn set_poll_interval_secs(&self, secs: u64) {
        self.poll_interval_secs.store(
            secs.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS),
            Ordering::Relaxed,
        );
    }

    /// Re-read the event log directly (lock-free) and notify observers.
    pub fn refresh_logs(&mut self, cx: &mut Context<Self>) {
        self.log_entries = self.event_log.read_recent(MAX_LOG_ENTRIES);
        self.push_tray_snapshot();
        cx.notify();
    }

    /// Open the single-instance Settings window, or focus it if already open.
    pub fn open_settings_window(&mut self, cx: &mut Context<Self>) {
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;

        if let Some(handle) = self.settings_window {
            let focused = handle
                .update(cx, |_, window, _| {
                    window.activate_window();
                })
                .is_ok();
            if focused {
                cx.notify();
                return;
            }
            self.settings_window = None;
        }
        if self.settings_opening {
            cx.notify();
            return;
        }

        let app_entity = cx.entity().clone();
        let initial_status = self.status.clone();
        let bounds = Bounds::centered(
            None,
            size(px(SETTINGS_WINDOW_WIDTH_PX), px(SETTINGS_WINDOW_HEIGHT_PX)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(SETTINGS_WINDOW_TITLE.into()),
                ..Default::default()
            }),
            is_resizable: false,
            window_min_size: Some(size(
                px(SETTINGS_WINDOW_WIDTH_PX),
                px(SETTINGS_WINDOW_HEIGHT_PX),
            )),
            app_id: Some("asusfangui".to_string()),
            ..Default::default()
        };

        self.settings_opening = true;
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let focus_handle = cx.focus_handle();
                focus_handle.focus(window, cx);
                SettingsView::new(app_entity, initial_status, focus_handle, cx)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.settings_opening = false;
                if let Ok(handle) = result {
                    this.settings_window = Some(handle);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Open the single-instance Logs window, or focus it (optionally applying a filter).
    pub fn open_logs_window(&mut self, initial_filter: Option<LogFilter>, cx: &mut Context<Self>) {
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;
        self.log_entries = self.event_log.read_recent(MAX_LOG_ENTRIES);

        if let Some(handle) = self.logs_window {
            let focused = handle
                .update(cx, |view, window, cx| {
                    if let Some(filter) = initial_filter {
                        view.set_filter(filter, cx);
                    } else {
                        cx.notify();
                    }
                    window.activate_window();
                })
                .is_ok();
            if focused {
                cx.notify();
                return;
            }
            self.logs_window = None;
        }
        if self.logs_opening {
            cx.notify();
            return;
        }

        let app_entity = cx.entity().clone();
        let filter = initial_filter.unwrap_or(LogFilter::All);
        let bounds = Bounds::centered(
            None,
            size(px(LOGS_WINDOW_WIDTH_PX), px(LOGS_WINDOW_HEIGHT_PX)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(LOGS_WINDOW_TITLE.into()),
                ..Default::default()
            }),
            is_resizable: true,
            window_min_size: Some(size(px(LOGS_WINDOW_WIDTH_PX), px(LOGS_WINDOW_HEIGHT_PX))),
            app_id: Some("asusfangui".to_string()),
            ..Default::default()
        };

        self.logs_opening = true;
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let focus_handle = cx.focus_handle();
                focus_handle.focus(window, cx);
                LogsView::new(app_entity, filter, focus_handle, cx)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.logs_opening = false;
                if let Ok(handle) = result {
                    this.logs_window = Some(handle);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_telemetry(&mut self, fresh: StatusPayload) {
        self.status.hwmon_path = fresh.hwmon_path;
        self.status.rpm_hwmon_path = fresh.rpm_hwmon_path;
        self.status.temp_scale = fresh.temp_scale;
        self.status.channels = fresh.channels;
        self.status.fan_rpm = fresh.fan_rpm;
        self.status.fans = fresh.fans;
        self.status.enable_states = fresh.enable_states;
        self.status.temperatures = fresh.temperatures;
        self.status.system_power_mode = fresh.system_power_mode;
        self.status.system_power_mode_source = fresh.system_power_mode_source;
        self.status.effective_profile = fresh.effective_profile;
        self.status.pwm1_enable = fresh.pwm1_enable;
        self.status.pwm2_enable = fresh.pwm2_enable;
        self.status.hwmon_error = fresh.hwmon_error;
    }

    pub fn toggle_tools_menu(&mut self, cx: &mut Context<Self>) {
        self.manual_dropdown_open = false;
        self.tools_menu_open = !self.tools_menu_open;
        cx.notify();
    }

    pub fn toggle_manual_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.mode_choice != MainModeChoice::Manual || self.busy {
            return;
        }
        self.tools_menu_open = false;
        self.manual_dropdown_open = !self.manual_dropdown_open;
        cx.notify();
    }

    pub fn close_menus(&mut self, cx: &mut Context<Self>) {
        if self.tools_menu_open || self.manual_dropdown_open {
            self.tools_menu_open = false;
            self.manual_dropdown_open = false;
            cx.notify();
        }
    }

    pub fn select_mode_choice(&mut self, choice: MainModeChoice, cx: &mut Context<Self>) {
        let changed = self.mode_choice != choice || self.manual_dropdown_open;
        self.mode_choice = choice;
        self.manual_dropdown_open = false;
        if changed {
            cx.notify();
        }
    }

    pub fn select_manual_profile(&mut self, profile: &str, cx: &mut Context<Self>) {
        let (_, normalized) = split_user_mode(Some(profile), &self.manual_profile);
        self.mode_choice = MainModeChoice::Manual;
        self.manual_profile = normalized;
        self.manual_dropdown_open = false;
        cx.notify();
    }

    pub fn refresh_status(&mut self, cx: &mut Context<Self>) {
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;
        let controller = create_controller();
        let event_log = self.event_log.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let status = controller.status(true);
            let logs = event_log.read_recent(MAX_LOG_ENTRIES);
            let _ = tx.send((status, logs));
        });

        cx.spawn(async move |weak, cx| {
            let (payload, logs) = loop {
                match rx.try_recv() {
                    Ok(p) => break p,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = weak.update(cx, |this, cx| {
                let (choice, manual) =
                    split_user_mode(payload.user_mode.as_deref(), &this.manual_profile);
                this.mode_choice = choice;
                this.manual_profile = manual;
                this.status = payload;
                this.log_entries = logs;
                this.push_tray_snapshot();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn do_setup(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;
        self.feedback = Some((false, "Setting up profiles…".to_string()));
        self.push_tray_snapshot();
        cx.notify();

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(run_privileged_cmd(&["setup"]));
        });

        cx.spawn(async move |weak, cx| {
            let result = loop {
                match rx.try_recv() {
                    Ok(r) => break r,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.feedback = Some((
                            false,
                            "Setup complete. Factory Default and custom profiles are ready."
                                .to_string(),
                        ));
                        this.refresh_status(cx);
                    }
                    Err(err) => {
                        this.feedback = Some((true, format_command_error("Setup failed", &err)));
                        this.refresh_logs(cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn apply_choice(&mut self, cx: &mut Context<Self>) {
        let mode = effective_cli_mode(self.mode_choice, &self.manual_profile);
        self.apply_mode(mode, false, cx);
    }

    fn apply_mode(&mut self, mode: String, reveal_on_error: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;
        self.feedback = Some((false, format!("Applying mode '{mode}'…")));
        self.push_tray_snapshot();
        cx.notify();

        let applied_mode = mode.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(run_privileged_cmd(&["set-mode", &mode]));
        });

        cx.spawn(async move |weak, cx| {
            let result = loop {
                match rx.try_recv() {
                    Ok(r) => break r,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.feedback = Some((
                            false,
                            format!("Mode '{applied_mode}' applied successfully."),
                        ));
                        this.refresh_status(cx);
                    }
                    Err(err) => {
                        this.feedback = Some((true, format_command_error("Apply failed", &err)));
                        this.refresh_logs(cx);
                        if reveal_on_error && this.main_window.is_none() {
                            this.open_main_window(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub fn open_reset_confirm(&mut self, cx: &mut Context<Self>) {
        if !self.status.initialized || self.busy {
            return;
        }
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;
        self.confirm_reset_open = true;
        cx.notify();
    }

    pub fn cancel_reset(&mut self, cx: &mut Context<Self>) {
        self.confirm_reset_open = false;
        cx.notify();
    }

    pub fn confirm_reset(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.confirm_reset_open = false;
        self.busy = true;
        self.feedback = Some((false, "Resetting to Factory Default…".to_string()));
        self.push_tray_snapshot();
        cx.notify();

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(run_privileged_cmd(&["reset"]));
        });

        cx.spawn(async move |weak, cx| {
            let result = loop {
                match rx.try_recv() {
                    Ok(r) => break r,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.feedback = Some((
                            false,
                            "Reset complete. Fan curves restored to Factory Default.".to_string(),
                        ));
                        this.refresh_status(cx);
                    }
                    Err(err) => {
                        this.feedback = Some((true, format_command_error("Reset failed", &err)));
                        this.refresh_logs(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn dispatch_update_event(&mut self, event: UpdateEvent, cx: &mut Context<Self>) {
        let prev = std::mem::replace(&mut self.update_modal, UpdateModalState::Hidden);
        let canceled_check =
            matches!(prev, UpdateModalState::Checking) && matches!(event, UpdateEvent::Close);
        let (next, action) = prev.transition(event);
        if canceled_check {
            self.update_check_gen = self.update_check_gen.wrapping_add(1);
        }
        self.update_modal = next;
        cx.notify();

        match action {
            UpdateAction::None => {}
            UpdateAction::CheckLatest => {
                self.update_check_gen = self.update_check_gen.wrapping_add(1);
                let check_gen = self.update_check_gen;
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(check_latest_release(APP_VERSION));
                });

                cx.spawn(async move |weak, cx| {
                    let result = loop {
                        match rx.try_recv() {
                            Ok(r) => break r,
                            Err(mpsc::TryRecvError::Empty) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(40))
                                    .await;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        }
                    };
                    let _ = weak.update(cx, |this, cx| {
                        if this.update_check_gen != check_gen {
                            return;
                        }
                        let ev = match result {
                            Ok(info) => UpdateEvent::CheckSucceeded(info),
                            Err(err) => UpdateEvent::CheckFailed(err.to_string()),
                        };
                        this.dispatch_update_event(ev, cx);
                    });
                })
                .detach();
            }
            UpdateAction::RunSelfUpdate(args) => {
                let args_owned: Vec<String> = args.into_iter().map(str::to_string).collect();
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    let refs: Vec<&str> = args_owned.iter().map(String::as_str).collect();
                    let _ = tx.send(run_privileged_cmd(&refs));
                });

                cx.spawn(async move |weak, cx| {
                    let result = loop {
                        match rx.try_recv() {
                            Ok(r) => break r,
                            Err(mpsc::TryRecvError::Empty) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(50))
                                    .await;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        }
                    };
                    let _ = weak.update(cx, |this, cx| match result {
                        Ok(stdout) => {
                            let parsed = serde_json::from_str::<SelfUpdateResult>(&stdout);
                            match parsed {
                                Ok(res) if res.ok && res.status == "updated" => {
                                    // Release the single-instance D-Bus name before spawning the
                                    // replacement binary so it does not exit as a duplicate.
                                    if let Some(tray) = &this.tray {
                                        tray.shutdown();
                                    }
                                    if let Err(err) = spawn_detached_self() {
                                        this.dispatch_update_event(
                                            UpdateEvent::UpdateFailed(format!(
                                                "Updated to v{}, but failed to relaunch automatically: {err}",
                                                res.updated_to
                                            )),
                                            cx,
                                        );
                                        return;
                                    }
                                    this.dispatch_update_event(UpdateEvent::UpdateSucceeded, cx);
                                    this.quit_app(cx);
                                }
                                Ok(res) if res.ok && res.status == "up_to_date" => {
                                    this.update_modal = UpdateModalState::UpToDate {
                                        current: res.updated_to,
                                    };
                                    cx.notify();
                                }
                                Ok(res) if res.ok && res.status == "ahead" => {
                                    this.update_modal = UpdateModalState::Ahead {
                                        current: res.updated_from,
                                        latest: res.updated_to,
                                    };
                                    cx.notify();
                                }
                                Ok(res) => {
                                    this.dispatch_update_event(
                                        UpdateEvent::UpdateFailed(format!(
                                            "Unexpected self-update status: {}",
                                            res.status
                                        )),
                                        cx,
                                    );
                                }
                                Err(err) => {
                                    this.dispatch_update_event(
                                        UpdateEvent::UpdateFailed(format!(
                                            "Invalid self-update response: {err}"
                                        )),
                                        cx,
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            let msg = format_command_error("Update failed", &err);
                            this.dispatch_update_event(UpdateEvent::UpdateFailed(msg), cx);
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub fn open_update_check(&mut self, cx: &mut Context<Self>) {
        self.tools_menu_open = false;
        self.manual_dropdown_open = false;
        self.dispatch_update_event(UpdateEvent::OpenAndCheck, cx);
    }

    pub fn confirm_update(&mut self, cx: &mut Context<Self>) {
        self.dispatch_update_event(UpdateEvent::ConfirmUpdate, cx);
    }

    pub fn retry_update_check(&mut self, cx: &mut Context<Self>) {
        self.dispatch_update_event(UpdateEvent::Retry, cx);
    }

    pub fn close_update_modal(&mut self, cx: &mut Context<Self>) {
        self.dispatch_update_event(UpdateEvent::Close, cx);
    }

    /// Close overlays first on `Esc`; returns `true` if the window itself should close.
    pub fn handle_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.tools_menu_open || self.manual_dropdown_open {
            self.tools_menu_open = false;
            self.manual_dropdown_open = false;
            cx.notify();
            return false;
        }
        if self.confirm_reset_open {
            self.confirm_reset_open = false;
            cx.notify();
            return false;
        }
        if self.update_modal.is_visible() {
            self.dispatch_update_event(UpdateEvent::Close, cx);
            return false;
        }
        true
    }
}
