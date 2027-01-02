//! Headless CLI and systemd daemon binary logic for `asusfanctl`.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::io::RawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use asus_fan_core::battery::{
    BatteryChargeStatus, MAX_BATTERY_CHARGE_LIMIT, MIN_BATTERY_CHARGE_LIMIT,
};
use asus_fan_core::controller::FanController;
use asus_fan_core::curves::EDITABLE_PROFILE_NAMES;
use asus_fan_core::error::AsusFanError;
use asus_fan_core::event_log::{LogEntry, LogLevel};
use asus_fan_core::installer::{
    current_install_origin, remove_legacy_user_gui_files_in_home, remove_user_artifacts_in_home,
    run_install, run_uninstall, write_user_file_from_reader, InstallOptions, InstallOrigin,
};
use asus_fan_core::state::{StateStore, DEFAULT_STATE_DIR};
use asus_fan_core::updater::{
    check_latest_release, run_self_update_via_installer, SelfUpdateResult,
};
use asus_fan_core::watcher::FanWatcher;
use asus_fan_core::APP_VERSION;
use clap::error::ErrorKind as ClapErrorKind;
use clap::{Parser, Subcommand};
use serde::Serialize;

/// Maximum stdin payload size accepted by `asusfanctl save-profile` (64 KiB).
pub const MAX_PROFILE_STDIN_BYTES: usize = 65_536;
const MAX_BATTERY_LIMIT_STDIN_BYTES: usize = 16;

const VALID_SYNC_SOURCES: &[&str] = &["cli", "boot", "wake", "watch"];

/// Environment override variables stripped when `asusfanctl` runs under `sudo`.
pub const OVERRIDE_ENV_VARS: &[&str] = &[
    "ASUS_FAN_STATE_DIR",
    "ASUS_FAN_HWMON_DIR",
    "ASUS_FAN_RPM_HWMON_DIR",
    "ASUS_FAN_POWER_MODE",
    "ASUS_FAN_PLATFORM_PROFILE_FILE",
    "ASUS_FAN_SENSOR_HWMON_ROOT",
    "ASUS_FAN_PCI_ROOT",
    "ASUS_FAN_DRY_RUN",
    "ASUS_FAN_CTL_CMD",
];

static SIGNAL_STOP: AtomicBool = AtomicBool::new(false);
static SIGNAL_PIPE_WR: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    SIGNAL_STOP.store(true, Ordering::Release);
    let fd = SIGNAL_PIPE_WR.load(Ordering::Acquire);
    if fd >= 0 {
        let byte = [1u8; 1];
        unsafe {
            libc::write(fd, byte.as_ptr().cast(), 1);
        }
    }
}

struct SignalGuard {
    wr_fd: RawFd,
    prev_term: libc::sighandler_t,
    prev_int: libc::sighandler_t,
    relay: Option<thread::JoinHandle<()>>,
}

impl SignalGuard {
    fn install(stop: Arc<AtomicBool>) -> io::Result<Self> {
        SIGNAL_STOP.store(false, Ordering::Release);
        let mut fds = [-1 as RawFd; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let rd_fd = fds[0];
        let wr_fd = fds[1];

        unsafe {
            for fd in [rd_fd, wr_fd] {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
            }
            let wr_flags = libc::fcntl(wr_fd, libc::F_GETFL);
            if wr_flags >= 0 {
                libc::fcntl(wr_fd, libc::F_SETFL, wr_flags | libc::O_NONBLOCK);
            }
        }

        SIGNAL_PIPE_WR.store(wr_fd, Ordering::Release);
        let handler = handle_shutdown_signal as *const () as usize;
        let prev_term = unsafe { libc::signal(libc::SIGTERM, handler) };
        let prev_int = unsafe { libc::signal(libc::SIGINT, handler) };

        let relay = thread::spawn(move || {
            let mut buf = [0u8; 1];
            loop {
                let n = unsafe { libc::read(rd_fd, buf.as_mut_ptr().cast(), 1) };
                if n > 0 || SIGNAL_STOP.load(Ordering::Acquire) {
                    stop.store(true, Ordering::Release);
                    break;
                }
                if n == 0 {
                    break;
                }
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    break;
                }
            }
            unsafe {
                libc::close(rd_fd);
            }
        });

        Ok(Self {
            wr_fd,
            prev_term,
            prev_int,
            relay: Some(relay),
        })
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        unsafe {
            libc::signal(libc::SIGTERM, self.prev_term);
            libc::signal(libc::SIGINT, self.prev_int);
        }
        SIGNAL_PIPE_WR.store(-1, Ordering::Release);
        unsafe {
            libc::close(self.wr_fd);
        }
        if let Some(handle) = self.relay.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "asusfanctl",
    version = APP_VERSION,
    about = "ASUS laptop custom fan curve controller (asus-nb-wmi / asus_custom_fan_curve)"
)]
struct Cli {
    /// Do not write to hwmon sysfs or state files.
    #[arg(long, global = true)]
    dry_run: bool,

    /// Override state directory (forbidden under sudo).
    #[arg(long, value_name = "PATH", global = true)]
    state_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print current device, sensor, power mode, and profile status as JSON.
    Status {
        /// Include full 6-profile curve tables in JSON output.
        #[arg(long)]
        with_curves: bool,
    },
    /// Print battery charge-limit support and the current/saved threshold as JSON.
    BatteryLimitStatus,
    /// Apply and persist a battery charge threshold read from stdin.
    SetBatteryLimit,
    /// Capture factory curves and generate Quiet/Balanced/Performance profiles.
    Setup,
    /// Save user mode and apply the resolved curve to hwmon.
    SetMode {
        /// Mode: factory, auto, quiet, balanced, performance, user1, or user2.
        mode: String,
    },
    /// Validate and save a custom fan profile (user1 or user2) from stdin JSON.
    SaveProfile {
        /// Editable custom profile name: user1 or user2.
        profile: String,
    },
    /// Print recent backend event log entries as JSON (newest first).
    Logs {
        /// Maximum number of log entries to return (clamped to 1..=500).
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Clear the backend event log file.
    ClearLogs,
    /// Re-detect hwmon and reapply the saved mode.
    Sync {
        /// Origin label recorded in the event log: cli, boot, wake, or watch.
        #[arg(long, default_value = "cli")]
        source: String,
    },
    /// Restore factory curves and remove active custom config.
    Reset,
    /// Watch Power Mode changes and hwmon drift.
    Watch {
        /// Debounce window in milliseconds for coalescing D-Bus signals.
        #[arg(long, default_value_t = 500)]
        debounce_ms: u64,
        /// Sysfs polling interval in milliseconds.
        #[arg(long, default_value_t = 2000)]
        poll_ms: u64,
    },
    /// Check GitHub Releases for a newer version.
    CheckUpdate,
    /// Download, verify, and apply the latest release tarball (root via sudo only).
    SelfUpdate,
    /// Install system and desktop components from a local payload or GitHub Release.
    Install {
        /// Specific release tag to download (for example: v0.9.0).
        #[arg(long)]
        version: Option<String>,
        /// Use an already-extracted local release payload directory.
        #[arg(long)]
        payload_dir: Option<PathBuf>,
        /// Internal flag used by `asusfanctl self-update`.
        #[arg(long)]
        from_updater: bool,
    },
    /// Restore factory curves and remove all current and legacy artifacts.
    Uninstall,
    /// Internal helper: atomically write a single user-space file from stdin.
    #[command(hide = true)]
    InternalWriteUserFile {
        /// Octal file permissions (for example: 0644 or 0755).
        #[arg(long)]
        mode: String,
        /// Destination file path inside the target user's home directory.
        #[arg(long)]
        dest: PathBuf,
    },
    /// Internal helper: remove user-space artifacts inside the given home directory.
    #[command(hide = true)]
    InternalRemoveUserArtifacts {
        /// Target user's home directory.
        #[arg(long)]
        home: PathBuf,
        /// Preserve ~/.config/asusfangui and ~/.config/autostart/asusfangui.desktop.
        #[arg(long)]
        preserve_config: bool,
    },
}

#[derive(Debug, Serialize)]
struct WatchStopPayload<'a> {
    ok: bool,
    action: &'a str,
    status: &'a str,
}

#[derive(Debug, Serialize)]
struct LogsPayload {
    ok: bool,
    entries: Vec<LogEntry>,
}

#[derive(Debug, Serialize)]
struct BatteryLimitPayload {
    ok: bool,
    supported_batteries: usize,
    current_threshold: Option<u8>,
    saved_threshold: Option<u8>,
}

impl From<BatteryChargeStatus> for BatteryLimitPayload {
    fn from(status: BatteryChargeStatus) -> Self {
        Self {
            ok: true,
            supported_batteries: status.supported_batteries,
            current_threshold: status.current_threshold,
            saved_threshold: status.saved_threshold,
        }
    }
}

#[derive(Debug, Serialize)]
struct DryRunActionPayload<'a> {
    ok: bool,
    action: &'a str,
    status: &'a str,
    dry_run: bool,
}

#[derive(Debug, Serialize)]
struct ErrorPayload<'a> {
    ok: bool,
    error: &'a str,
    message: String,
}

enum CliError {
    Core(AsusFanError),
    InvalidArguments(String),
}

impl From<AsusFanError> for CliError {
    fn from(err: AsusFanError) -> Self {
        Self::Core(err)
    }
}

impl From<io::Error> for CliError {
    fn from(err: io::Error) -> Self {
        Self::Core(AsusFanError::Io(err))
    }
}

fn is_non_root_sudo_user(sudo_user: Option<&str>) -> bool {
    sudo_user
        .map(str::trim)
        .is_some_and(|user| !user.is_empty() && user != "root")
}

fn is_override_env_key(key: &str) -> bool {
    OVERRIDE_ENV_VARS.contains(&key) || key.starts_with("ASUS_FAN_")
}

/// Reject `--state-dir` when invoked as root (`euid == 0`) with a non-root `SUDO_USER`.
pub fn enforce_sudo_privilege_boundary(
    euid: u32,
    sudo_user: Option<&str>,
    has_state_dir_flag: bool,
) -> Result<(), AsusFanError> {
    if euid == 0 && is_non_root_sudo_user(sudo_user) && has_state_dir_flag {
        return Err(AsusFanError::PrivilegeError(
            "--state-dir is forbidden when running via sudo".to_string(),
        ));
    }
    Ok(())
}

/// Remove `ASUS_FAN_*` override entries from an environment map when invoked via sudo.
pub fn sanitize_env_map(env: &mut HashMap<String, String>, euid: u32, sudo_user: Option<&str>) {
    if euid == 0 && is_non_root_sudo_user(sudo_user) {
        env.retain(|k, _| !is_override_env_key(k));
    }
}

/// Remove `ASUS_FAN_*` override variables from the process environment under sudo.
pub fn sanitize_process_env(euid: u32, sudo_user: Option<&str>) {
    if euid == 0 && is_non_root_sudo_user(sudo_user) {
        let keys: Vec<String> = std::env::vars()
            .map(|(k, _)| k)
            .filter(|k| is_override_env_key(k))
            .collect();
        for key in keys {
            std::env::remove_var(key);
        }
    }
}

fn error_kind_and_code(err: &AsusFanError) -> (&'static str, i32) {
    match err {
        AsusFanError::HwmonNotFound(_) => ("HwmonNotFound", 1),
        AsusFanError::InvalidCurve(_) => ("InvalidCurve", 1),
        AsusFanError::InvalidMode(_) => ("InvalidMode", 2),
        AsusFanError::AlreadyInitialized(_) => ("AlreadyInitialized", 1),
        AsusFanError::NotInitialized(_) => ("NotInitialized", 1),
        AsusFanError::FactoryResetRefused(_) => ("FactoryResetRefused", 1),
        AsusFanError::StateError(_) => ("StateError", 1),
        AsusFanError::PrivilegeError(_) => ("PrivilegeError", 2),
        AsusFanError::UpdateFailed(_) => ("UpdateFailed", 1),
        AsusFanError::Io(_) => ("Io", 1),
    }
}

fn emit_error_json(kind: &str, message: String, code: i32) -> i32 {
    let payload = ErrorPayload {
        ok: false,
        error: kind,
        message,
    };
    match serde_json::to_string(&payload) {
        Ok(json) => eprintln!("{json}"),
        Err(_) => eprintln!("{{\"ok\":false,\"error\":\"{kind}\",\"message\":\"error\"}}"),
    }
    code
}

fn write_json<T: Serialize, W: Write>(writer: &mut W, value: &T) -> Result<(), AsusFanError> {
    let serialized = serde_json::to_string(value)
        .map_err(|err| AsusFanError::StateError(format!("Failed to serialize JSON: {err}")))?;
    writeln!(writer, "{serialized}")?;
    Ok(())
}

fn print_json<T: Serialize>(value: &T) -> Result<(), AsusFanError> {
    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, value)
}

fn resolve_state_dir(cli_state_dir: Option<PathBuf>) -> PathBuf {
    cli_state_dir.unwrap_or_else(|| {
        std::env::var("ASUS_FAN_STATE_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR))
    })
}

fn read_battery_limit_stdin<R: Read>(reader: &mut R) -> Result<u8, CliError> {
    let mut bytes = Vec::with_capacity(MAX_BATTERY_LIMIT_STDIN_BYTES);
    reader
        .take((MAX_BATTERY_LIMIT_STDIN_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BATTERY_LIMIT_STDIN_BYTES {
        return Err(CliError::InvalidArguments(
            "Battery charge limit input is too large".into(),
        ));
    }

    let value = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let value = value.strip_suffix(b"\r").unwrap_or(value);
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Err(CliError::InvalidArguments(
            "Expected one decimal battery charge limit from 40 through 100".into(),
        ));
    }

    let threshold = std::str::from_utf8(value)
        .map_err(|_| CliError::InvalidArguments("Battery charge limit must be ASCII".into()))?
        .parse::<u8>()
        .map_err(|_| {
            CliError::InvalidArguments(
                "Expected one decimal battery charge limit from 40 through 100".into(),
            )
        })?;
    if !(MIN_BATTERY_CHARGE_LIMIT..=MAX_BATTERY_CHARGE_LIMIT).contains(&threshold) {
        return Err(CliError::InvalidArguments(format!(
            "Battery charge limit must be between {MIN_BATTERY_CHARGE_LIMIT}% and {MAX_BATTERY_CHARGE_LIMIT}%"
        )));
    }
    Ok(threshold)
}

fn read_profile_from_stdin() -> Result<BTreeMap<String, Vec<(i32, i32)>>, CliError> {
    let mut buf = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_PROFILE_STDIN_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_PROFILE_STDIN_BYTES {
        return Err(CliError::InvalidArguments(format!(
            "Profile JSON payload exceeds {MAX_PROFILE_STDIN_BYTES} bytes"
        )));
    }
    serde_json::from_slice::<BTreeMap<String, Vec<(i32, i32)>>>(&buf)
        .map_err(|err| CliError::InvalidArguments(format!("Invalid profile JSON: {err}")))
}

fn parse_octal_mode(raw: &str) -> Result<u32, CliError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err(CliError::InvalidArguments(format!(
            "Invalid octal mode: {raw:?}"
        )));
    }
    let parsed = u32::from_str_radix(trimmed, 8)
        .map_err(|err| CliError::InvalidArguments(format!("Invalid octal mode {raw:?}: {err}")))?;
    if parsed > 0o777 {
        return Err(CliError::InvalidArguments(format!(
            "Refusing permission mode outside 0000..=0777: {raw:?}"
        )));
    }
    Ok(parsed)
}

fn execute(cli: Cli, euid: u32, sudo_user: Option<&str>) -> Result<(), CliError> {
    enforce_sudo_privilege_boundary(euid, sudo_user, cli.state_dir.is_some())?;
    sanitize_process_env(euid, sudo_user);

    let env_dry = std::env::var("ASUS_FAN_DRY_RUN")
        .ok()
        .is_some_and(|v| v.trim() == "1");
    let dry_run = cli.dry_run || env_dry;
    if dry_run
        && matches!(
            cli.command,
            Commands::Install { .. }
                | Commands::Uninstall
                | Commands::InternalWriteUserFile { .. }
                | Commands::InternalRemoveUserArtifacts { .. }
                | Commands::SetBatteryLimit
        )
    {
        return Err(CliError::InvalidArguments(
            "--dry-run is not supported for install/uninstall/battery-limit commands".to_string(),
        ));
    }
    let state_dir = resolve_state_dir(cli.state_dir);
    let controller = FanController::new(StateStore::new(state_dir), dry_run);

    match cli.command {
        Commands::Status { with_curves } => {
            let status = controller.status(with_curves);
            print_json(&status)?;
            Ok(())
        }
        Commands::BatteryLimitStatus => {
            let status = controller.battery_charge_status()?;
            print_json(&BatteryLimitPayload::from(status))?;
            Ok(())
        }
        Commands::SetBatteryLimit => {
            let threshold = read_battery_limit_stdin(&mut io::stdin().lock())?;
            let status = controller.set_battery_charge_limit(threshold)?;
            print_json(&BatteryLimitPayload::from(status))?;
            Ok(())
        }
        Commands::Setup => {
            let res = controller.setup()?;
            print_json(&res)?;
            Ok(())
        }
        Commands::SetMode { mode } => {
            let res = controller.set_mode(&mode)?;
            print_json(&res)?;
            Ok(())
        }
        Commands::SaveProfile { profile } => {
            if !EDITABLE_PROFILE_NAMES.contains(&profile.as_str()) {
                return Err(AsusFanError::InvalidMode(format!(
                    "Profile {profile:?} is not editable. Choose one of {EDITABLE_PROFILE_NAMES:?}"
                ))
                .into());
            }
            let curves = read_profile_from_stdin()?;
            let res = controller.save_custom_profile(&profile, &curves)?;
            print_json(&res)?;
            Ok(())
        }
        Commands::Logs { limit } => {
            let clamped = limit.clamp(1, 500);
            let entries = controller.event_log().read_recent(clamped);
            print_json(&LogsPayload { ok: true, entries })?;
            Ok(())
        }
        Commands::ClearLogs => {
            let status = if dry_run {
                "dry_run"
            } else {
                controller.event_log().clear()?;
                "cleared"
            };
            print_json(&DryRunActionPayload {
                ok: true,
                action: "clear-logs",
                status,
                dry_run,
            })?;
            Ok(())
        }
        Commands::Sync { source } => {
            if !VALID_SYNC_SOURCES.contains(&source.as_str()) {
                return Err(CliError::InvalidArguments(format!(
                    "Invalid sync source: {source:?}. Choose one of {VALID_SYNC_SOURCES:?}"
                )));
            }
            let res = controller.with_log_source(source).sync()?;
            print_json(&res)?;
            Ok(())
        }
        Commands::Reset => {
            let res = controller.reset()?;
            print_json(&res)?;
            Ok(())
        }
        Commands::Watch {
            debounce_ms,
            poll_ms,
        } => {
            let watcher = FanWatcher::new(
                controller.with_log_source("watch"),
                Duration::from_millis(debounce_ms),
                Duration::from_millis(poll_ms),
            );
            let stop = Arc::new(AtomicBool::new(false));
            let _guard = SignalGuard::install(Arc::clone(&stop))?;
            watcher.run(stop)?;
            print_json(&WatchStopPayload {
                ok: true,
                action: "watch",
                status: "stopped",
            })?;
            Ok(())
        }
        Commands::CheckUpdate => {
            let res = check_latest_release(APP_VERSION)?;
            print_json(&res)?;
            Ok(())
        }
        Commands::SelfUpdate => {
            execute_self_update_with_origin(
                &controller,
                current_install_origin(),
                euid,
                sudo_user,
                dry_run,
                io::stdout().lock(),
                run_self_update_via_installer,
            )?;
            Ok(())
        }
        Commands::Install {
            version,
            payload_dir,
            from_updater,
        } => {
            let env: HashMap<String, String> = std::env::vars().collect();
            let opts = InstallOptions {
                version,
                payload_dir,
                from_updater,
            };
            run_install(&opts, &env)?;
            Ok(())
        }
        Commands::Uninstall => {
            let env: HashMap<String, String> = std::env::vars().collect();
            run_uninstall(&env)?;
            Ok(())
        }
        Commands::InternalWriteUserFile { mode, dest } => {
            let parsed_mode = parse_octal_mode(&mode)?;
            write_user_file_from_reader(&dest, parsed_mode, &mut io::stdin().lock())?;
            Ok(())
        }
        Commands::InternalRemoveUserArtifacts {
            home,
            preserve_config,
        } => {
            if preserve_config {
                remove_legacy_user_gui_files_in_home(&home)?;
            } else {
                remove_user_artifacts_in_home(&home)?;
            }
            Ok(())
        }
    }
}

fn execute_self_update_with_origin<W, F>(
    controller: &FanController,
    origin: InstallOrigin,
    euid: u32,
    sudo_user: Option<&str>,
    dry_run: bool,
    writer: W,
    installer: F,
) -> Result<(), AsusFanError>
where
    W: Write,
    F: FnOnce(&str, &str) -> Result<SelfUpdateResult, AsusFanError>,
{
    if origin == InstallOrigin::SystemPackage {
        return Err(AsusFanError::UpdateFailed(
            "self-update is disabled for system package installs. Upgrade with your package manager (apt, dnf, or zypper).".to_string(),
        ));
    }
    execute_self_update(controller, euid, sudo_user, dry_run, writer, installer)
}

fn execute_self_update<W, F>(
    controller: &FanController,
    euid: u32,
    sudo_user: Option<&str>,
    dry_run: bool,
    mut writer: W,
    installer: F,
) -> Result<(), AsusFanError>
where
    W: Write,
    F: FnOnce(&str, &str) -> Result<SelfUpdateResult, AsusFanError>,
{
    if euid != 0 {
        return Err(AsusFanError::PrivilegeError(
            "self-update requires root privileges via sudo".to_string(),
        ));
    }
    let user = sudo_user
        .map(str::trim)
        .filter(|u| !u.is_empty() && *u != "root")
        .ok_or_else(|| {
            AsusFanError::PrivilegeError(
                "self-update requires a valid non-root SUDO_USER".to_string(),
            )
        })?;

    if dry_run {
        return write_json(
            &mut writer,
            &DryRunActionPayload {
                ok: true,
                action: "self-update",
                status: "dry_run",
                dry_run: true,
            },
        );
    }

    match installer(APP_VERSION, user) {
        Ok(res) => {
            if res.status == "updated" {
                controller.event_log().append(
                    LogLevel::Info,
                    "updater",
                    "self-update",
                    format!("Updated from {} to {}", res.updated_from, res.updated_to),
                );
            }
            write_json(&mut writer, &res)
        }
        Err(err) => {
            controller.event_log().append(
                LogLevel::Error,
                "updater",
                "self-update",
                err.to_string(),
            );
            Err(err)
        }
    }
}

/// Parse arguments and execute `asusfanctl`, returning the process exit code.
pub fn run_with<I, T>(args: I, euid: u32, sudo_user: Option<&str>) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) => {
            return match err.kind() {
                ClapErrorKind::DisplayHelp | ClapErrorKind::DisplayVersion => {
                    let _ = err.print();
                    0
                }
                _ => emit_error_json("InvalidArguments", err.to_string().trim().to_string(), 2),
            };
        }
    };

    match execute(cli, euid, sudo_user) {
        Ok(()) => 0,
        Err(CliError::Core(err)) => {
            let (kind, code) = error_kind_and_code(&err);
            emit_error_json(kind, err.to_string(), code)
        }
        Err(CliError::InvalidArguments(msg)) => emit_error_json("InvalidArguments", msg, 2),
    }
}

/// Run `asusfanctl` using `std::env::args_os()`, effective UID, and `SUDO_USER`.
pub fn run() -> i32 {
    let euid = unsafe { libc::geteuid() } as u32;
    let sudo_user = std::env::var("SUDO_USER").ok();
    run_with(std::env::args_os(), euid, sudo_user.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn self_update_dry_run_authorized_short_circuits_without_installer_or_log() {
        let tmp = TempDir::new().expect("tempdir");
        let controller = FanController::new(StateStore::new(tmp.path()), true);
        let mut out = Vec::new();
        let mut installer_called = false;

        let res = execute_self_update(
            &controller,
            0,
            Some("alice"),
            true,
            &mut out,
            |_ver, _user| {
                installer_called = true;
                panic!("dry-run must not invoke installer or touch the network");
            },
        );

        assert!(res.is_ok(), "authorized dry-run self-update must succeed");
        assert!(!installer_called);
        let json: serde_json::Value =
            serde_json::from_slice(&out).expect("dry-run self-update output must be valid JSON");
        assert_eq!(json["ok"], serde_json::Value::Bool(true));
        assert_eq!(
            json["action"],
            serde_json::Value::String("self-update".to_string())
        );
        assert_eq!(
            json["status"],
            serde_json::Value::String("dry_run".to_string())
        );
        assert_eq!(json["dry_run"], serde_json::Value::Bool(true));
        assert!(
            !tmp.path().join("events.log").exists(),
            "dry-run self-update must not write events.log"
        );
    }

    #[test]
    fn self_update_dry_run_rejects_unauthorized_callers_with_privilege_error() {
        let tmp = TempDir::new().expect("tempdir");
        let controller = FanController::new(StateStore::new(tmp.path()), true);

        for (euid, sudo_user) in [(1000, None), (0, Some("root")), (0, None)] {
            let mut out = Vec::new();
            let mut installer_called = false;
            let res = execute_self_update(
                &controller,
                euid,
                sudo_user,
                true,
                &mut out,
                |_ver, _user| {
                    installer_called = true;
                    panic!("unauthorized dry-run must not invoke installer");
                },
            );
            assert!(
                matches!(res, Err(AsusFanError::PrivilegeError(_))),
                "expected PrivilegeError for euid={euid}, sudo_user={sudo_user:?}, got {res:?}"
            );
            assert!(!installer_called);
            assert!(out.is_empty());
        }
        assert!(!tmp.path().join("events.log").exists());
    }

    #[test]
    fn battery_limit_stdin_parses_only_bounded_percentages() {
        assert!(matches!(
            read_battery_limit_stdin(&mut io::Cursor::new(b"40\n")),
            Ok(40)
        ));
        assert!(matches!(
            read_battery_limit_stdin(&mut io::Cursor::new(b"100\n")),
            Ok(100)
        ));
        for raw in [b"39\n".as_slice(), b"101\n", b"eighty\n", b"80 90\n"] {
            assert!(read_battery_limit_stdin(&mut io::Cursor::new(raw)).is_err());
        }
        let oversized = vec![b'8'; MAX_BATTERY_LIMIT_STDIN_BYTES + 1];
        assert!(read_battery_limit_stdin(&mut io::Cursor::new(oversized)).is_err());
    }

    #[test]
    fn battery_limit_commands_have_fixed_argument_shapes() {
        let status = Cli::try_parse_from(["asusfanctl", "battery-limit-status"]).unwrap();
        assert!(matches!(status.command, Commands::BatteryLimitStatus));

        let set = Cli::try_parse_from(["asusfanctl", "set-battery-limit"]).unwrap();
        assert!(matches!(set.command, Commands::SetBatteryLimit));
        assert!(Cli::try_parse_from(["asusfanctl", "set-battery-limit", "80"]).is_err());
    }

    #[test]
    fn battery_limit_payload_serializes_status_and_saved_values() {
        let payload = BatteryLimitPayload {
            ok: true,
            supported_batteries: 1,
            current_threshold: Some(80),
            saved_threshold: Some(80),
        };
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["supported_batteries"], 1);
        assert_eq!(json["current_threshold"], 80);
        assert_eq!(json["saved_threshold"], 80);
    }

    #[test]
    fn self_update_refuses_system_package_origin() {
        let tmp = TempDir::new().expect("tempdir");
        let controller = FanController::new(StateStore::new(tmp.path()), false);
        let mut out = Vec::new();
        let mut installer_called = false;

        let res = execute_self_update_with_origin(
            &controller,
            InstallOrigin::SystemPackage,
            0,
            Some("alice"),
            false,
            &mut out,
            |_ver, _user| {
                installer_called = true;
                panic!("system package self-update must never invoke installer");
            },
        );

        assert!(!installer_called);
        assert!(out.is_empty());
        assert!(
            matches!(res, Err(AsusFanError::UpdateFailed(ref msg)) if msg.contains("package manager")),
            "expected UpdateFailed mentioning package manager, got: {res:?}"
        );
    }
}
