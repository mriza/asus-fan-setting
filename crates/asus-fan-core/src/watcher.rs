//! Event-driven Power Mode and kernel hwmon drift watcher.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::controller::FanController;
use crate::error::AsusFanError;
use crate::event_log::LogLevel;
use crate::hwmon::read_enable;
use crate::power_mode::resolve_target_profile;

const DEFAULT_DBUS_COMMANDS: &[&[&str]] = &[
    &[
        "gdbus",
        "monitor",
        "--system",
        "--dest",
        "org.freedesktop.UPower.PowerProfiles",
        "--object-path",
        "/org/freedesktop/UPower/PowerProfiles",
    ],
    &[
        "gdbus",
        "monitor",
        "--system",
        "--dest",
        "net.hadess.PowerProfiles",
        "--object-path",
        "/net/hadess/PowerProfiles",
    ],
];

const STOP_CHECK_SLICE: Duration = Duration::from_millis(50);
const DBUS_BACKOFF_INITIAL: Duration = Duration::from_secs(1);
const DBUS_BACKOFF_MAX: Duration = Duration::from_secs(30);
const DBUS_HEALTHY_RESET_AFTER: Duration = Duration::from_secs(30);

/// Compute the next exponential D-Bus monitor reconnect backoff, capped at 30 seconds.
pub fn next_reconnect_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(DBUS_BACKOFF_MAX)
}

/// Active status of the `asus-fan-watch.service` systemd unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Active,
    Inactive,
    Failed,
    Unknown,
}

/// Map raw `systemctl is-active` output to a normalized `ServiceState`.
pub fn parse_systemd_active_state(raw: &str) -> ServiceState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "active" => ServiceState::Active,
        "inactive" | "deactivating" => ServiceState::Inactive,
        "failed" => ServiceState::Failed,
        _ => ServiceState::Unknown,
    }
}

/// Query systemd for `asus-fan-watch.service` active status with a 1-second timeout.
pub fn read_watch_service_state() -> ServiceState {
    let systemctl = [
        "/usr/bin/systemctl",
        "/bin/systemctl",
        "/usr/sbin/systemctl",
        "/sbin/systemctl",
    ]
    .iter()
    .map(std::path::Path::new)
    .find(|path| path.is_file())
    .map(|path| path.to_path_buf());
    let Some(systemctl) = systemctl else {
        return ServiceState::Unknown;
    };
    let mut child = match Command::new(systemctl)
        .args(["is-active", "asus-fan-watch.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return ServiceState::Unknown,
    };

    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    terminate_child(&mut child);
                    return ServiceState::Unknown;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                terminate_child(&mut child);
                return ServiceState::Unknown;
            }
        }
    }

    let Some(mut stdout) = child.stdout.take() else {
        return ServiceState::Unknown;
    };
    let mut out = String::new();
    if stdout.read_to_string(&mut out).is_err() {
        return ServiceState::Unknown;
    }
    parse_systemd_active_state(&out)
}

fn terminate_child(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }

    let pid = child.id() as libc::pid_t;
    if pid > 0 {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }

    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }

    let _ = child.kill();
    let _ = child.wait();
}

fn wait_for_stop_or_timeout(stop: &AtomicBool, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(remaining.min(STOP_CHECK_SLICE));
    }
}

fn wait_for_wakeup_or_stop(wake: &(Mutex<bool>, Condvar), stop: &AtomicBool, timeout: Duration) {
    let (lock, cvar) = wake;
    let deadline = Instant::now() + timeout;
    let mut awakened = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*awakened && !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let slice = deadline
            .saturating_duration_since(now)
            .min(STOP_CHECK_SLICE);
        let (guard, _) = cvar
            .wait_timeout(awakened, slice)
            .unwrap_or_else(|e| e.into_inner());
        awakened = guard;
    }
    *awakened = false;
}

/// Monitors D-Bus PowerProfiles signals and sysfs platform-profile/hwmon drift.
#[derive(Clone)]
pub struct FanWatcher {
    controller: FanController,
    debounce: Duration,
    poll_interval: Duration,
    dbus_cmds: Vec<Vec<String>>,
    dbus_cmd_configured: bool,
}

impl FanWatcher {
    /// Create a new `FanWatcher` wrapping `controller`.
    pub fn new(controller: FanController, debounce: Duration, poll_interval: Duration) -> Self {
        Self {
            controller,
            debounce,
            poll_interval: poll_interval.max(Duration::from_millis(50)),
            dbus_cmds: Vec::new(),
            dbus_cmd_configured: false,
        }
    }

    /// Override the D-Bus monitor command (`None` or empty vec disables D-Bus monitoring).
    pub fn with_dbus_cmd(mut self, cmd: Option<Vec<String>>) -> Self {
        self.dbus_cmd_configured = true;
        self.dbus_cmds = cmd.filter(|parts| !parts.is_empty()).into_iter().collect();
        self
    }

    /// Override the ordered list of fallback D-Bus monitor commands.
    pub fn with_dbus_commands(mut self, cmds: Vec<Vec<String>>) -> Self {
        self.dbus_cmd_configured = true;
        self.dbus_cmds = cmds.into_iter().filter(|parts| !parts.is_empty()).collect();
        self
    }

    /// Check for system power mode change or `pwm*_enable` drift and sync if needed.
    /// Holds `state_store.locked()` strictly across `is_initialized()` and `load_config()`.
    pub fn check_and_sync_if_needed(
        &self,
        last_power_mode: Option<&str>,
    ) -> Result<(String, bool), AsusFanError> {
        self.check_and_sync_if_needed_quiet(last_power_mode, true)
    }

    fn check_and_sync_if_needed_quiet(
        &self,
        last_power_mode: Option<&str>,
        log_errors: bool,
    ) -> Result<(String, bool), AsusFanError> {
        let (cur_mode, _) = self.controller.read_power_mode();
        let cfg = {
            let _guard = self.controller.state_store().locked()?;
            if !self.controller.state_store().is_initialized() {
                return Ok((cur_mode, false));
            }
            self.controller.state_store().load_config()?
        };

        let target = resolve_target_profile(&cfg.mode, &cur_mode)?;
        let expected_enable = if target == "factory" { 2 } else { 1 };

        let mut needs_sync = last_power_mode.is_some_and(|prev| prev != cur_mode);
        if !needs_sync {
            let device = self.controller.discover_hwmon()?;
            for ch in &device.channels {
                if read_enable(&device, ch)? != expected_enable {
                    needs_sync = true;
                    break;
                }
            }
        }

        if needs_sync {
            self.controller.sync_with_error_logging(log_errors)?;
            return Ok((cur_mode, true));
        }
        Ok((cur_mode, false))
    }

    /// Consume an event line stream and coalesce bursts within `debounce` into one sync.
    pub fn run_debounced_events<I>(
        &self,
        events: I,
        stop: Arc<AtomicBool>,
    ) -> Result<usize, AsusFanError>
    where
        I: Iterator<Item = String> + Send + 'static,
    {
        let event_flag = Arc::new(AtomicBool::new(false));
        let stream_done = Arc::new(AtomicBool::new(false));

        let pump_flag = Arc::clone(&event_flag);
        let pump_done = Arc::clone(&stream_done);
        let pump_stop = Arc::clone(&stop);
        let pump = thread::spawn(move || {
            for line in events {
                if pump_stop.load(Ordering::Acquire) {
                    break;
                }
                if !line.trim().is_empty() {
                    pump_flag.store(true, Ordering::Release);
                }
            }
            pump_done.store(true, Ordering::Release);
        });

        let max_coalesce = (self.debounce * 4).min(Duration::from_secs(2));
        let mut first_pending: Option<Instant> = None;
        let mut sync_count = 0usize;
        while !stop.load(Ordering::Acquire) {
            if event_flag.swap(false, Ordering::AcqRel) {
                let started = *first_pending.get_or_insert_with(Instant::now);
                loop {
                    let elapsed = started.elapsed();
                    if elapsed >= max_coalesce {
                        break;
                    }
                    let wait = self.debounce.min(max_coalesce.saturating_sub(elapsed));
                    wait_for_stop_or_timeout(&stop, wait);
                    if stop.load(Ordering::Acquire) {
                        let _ = pump.join();
                        return Ok(sync_count);
                    }
                    if !event_flag.swap(false, Ordering::AcqRel) {
                        break;
                    }
                }
                event_flag.store(false, Ordering::Release);
                first_pending = None;
                self.controller.sync()?;
                sync_count += 1;
            } else if stream_done.load(Ordering::Acquire) {
                break;
            } else {
                thread::sleep(Duration::from_millis(10));
            }
        }

        let _ = pump.join();
        Ok(sync_count)
    }

    fn select_dbus_commands(&self) -> Vec<Vec<String>> {
        if self.dbus_cmd_configured {
            return self.dbus_cmds.clone();
        }
        let gdbus = ["/usr/bin/gdbus", "/bin/gdbus"]
            .iter()
            .map(std::path::Path::new)
            .find(|path| path.is_file())
            .map(|path| path.to_string_lossy().into_owned());
        let Some(gdbus) = gdbus else {
            return Vec::new();
        };
        DEFAULT_DBUS_COMMANDS
            .iter()
            .map(|parts| {
                let mut parts: Vec<String> = parts.iter().map(|s| (*s).to_string()).collect();
                if let Some(first) = parts.first_mut() {
                    *first = gdbus.clone();
                }
                parts
            })
            .collect()
    }

    /// Run initial sync, monitor D-Bus PowerProfiles signals, and poll sysfs until `stop` is set.
    pub fn run(&self, stop: Arc<AtomicBool>) -> Result<(), AsusFanError> {
        let mut last_sync_error: Option<String> = None;
        if let Err(exc) = self.controller.sync_with_error_logging(false) {
            let msg = exc.to_string();
            eprintln!("WARN: initial watcher sync failed: {msg}");
            self.controller
                .log_event_as(LogLevel::Error, "watch", "sync", &msg);
            last_sync_error = Some(msg);
        }

        let (mut last_mode, _) = self.controller.read_power_mode();
        let wake = Arc::new((Mutex::new(false), Condvar::new()));
        let pending_event = Arc::new(AtomicBool::new(false));
        let active_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let cmds = self.select_dbus_commands();
        let listener = if cmds.is_empty() {
            None
        } else {
            let listener_stop = Arc::clone(&stop);
            let listener_wake = Arc::clone(&wake);
            let listener_pending = Arc::clone(&pending_event);
            let listener_child = Arc::clone(&active_child);
            let listener_controller = self.controller.clone();

            Some(thread::spawn(move || {
                let mut backoff = DBUS_BACKOFF_INITIAL;
                let mut warned = false;
                while !listener_stop.load(Ordering::Acquire) {
                    let mut saw_healthy_run = false;
                    for cmd in &cmds {
                        if listener_stop.load(Ordering::Acquire) {
                            return;
                        }
                        let (program, args) = match cmd.split_first() {
                            Some(pair) => pair,
                            None => continue,
                        };
                        let started = Instant::now();
                        let mut child = match Command::new(program)
                            .args(args)
                            .stdin(Stdio::null())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::null())
                            .spawn()
                        {
                            Ok(c) => c,
                            Err(_) => continue,
                        };

                        let stdout = match child.stdout.take() {
                            Some(s) => s,
                            None => {
                                terminate_child(&mut child);
                                continue;
                            }
                        };

                        {
                            let mut slot = listener_child.lock().unwrap_or_else(|e| e.into_inner());
                            if listener_stop.load(Ordering::Acquire) {
                                drop(slot);
                                terminate_child(&mut child);
                                return;
                            }
                            *slot = Some(child);
                        }

                        let reader = BufReader::new(stdout);
                        for line in reader.lines() {
                            if listener_stop.load(Ordering::Acquire) {
                                break;
                            }
                            match line {
                                Ok(text) if !text.trim().is_empty() => {
                                    listener_pending.store(true, Ordering::Release);
                                    let (lock, cvar) = &*listener_wake;
                                    let mut awakened =
                                        lock.lock().unwrap_or_else(|e| e.into_inner());
                                    *awakened = true;
                                    cvar.notify_all();
                                }
                                Ok(_) => {}
                                Err(_) => break,
                            }
                        }

                        if let Some(mut child) = listener_child
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .take()
                        {
                            terminate_child(&mut child);
                        }

                        if started.elapsed() >= DBUS_HEALTHY_RESET_AFTER {
                            saw_healthy_run = true;
                            backoff = DBUS_BACKOFF_INITIAL;
                            warned = false;
                        }
                    }

                    if listener_stop.load(Ordering::Acquire) {
                        return;
                    }
                    if !saw_healthy_run && !warned {
                        listener_controller.log_event_as(
                            LogLevel::Warn,
                            "watch",
                            "watch",
                            "D-Bus PowerProfiles monitor unavailable or exited; \
                             continuing with polling",
                        );
                        warned = true;
                    }
                    wait_for_stop_or_timeout(&listener_stop, backoff);
                    backoff = next_reconnect_backoff(backoff);
                }
            }))
        };

        while !stop.load(Ordering::Acquire) {
            wait_for_wakeup_or_stop(&wake, &stop, self.poll_interval);
            if stop.load(Ordering::Acquire) {
                break;
            }
            if pending_event.load(Ordering::Acquire) {
                let first_pending = Instant::now();
                let max_coalesce = (self.debounce * 4).min(Duration::from_secs(2));
                while pending_event.swap(false, Ordering::AcqRel) && !stop.load(Ordering::Acquire) {
                    let elapsed = first_pending.elapsed();
                    if elapsed >= max_coalesce {
                        break;
                    }
                    let wait = self.debounce.min(max_coalesce.saturating_sub(elapsed));
                    wait_for_stop_or_timeout(&stop, wait);
                }
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            match self.check_and_sync_if_needed_quiet(Some(&last_mode), false) {
                Ok((mode, _)) => {
                    last_mode = mode;
                    last_sync_error = None;
                }
                Err(exc) => {
                    let msg = exc.to_string();
                    eprintln!("WARN: watcher sync failed: {msg}");
                    if last_sync_error.as_deref() != Some(&msg) {
                        self.controller
                            .log_event_as(LogLevel::Error, "watch", "sync", &msg);
                        last_sync_error = Some(msg);
                    }
                }
            }
        }

        stop.store(true, Ordering::Release);
        {
            let (lock, cvar) = &*wake;
            let mut awakened = lock.lock().unwrap_or_else(|e| e.into_inner());
            *awakened = true;
            cvar.notify_all();
        }

        if let Some(mut child) = active_child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            terminate_child(&mut child);
        }
        if let Some(handle) = listener {
            let _ = handle.join();
        }
        Ok(())
    }
}
