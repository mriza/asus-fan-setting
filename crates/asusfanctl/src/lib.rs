//! Headless CLI and systemd daemon binary logic for `asusfanctl`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::io::RawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use asus_fan_core::controller::FanController;
use asus_fan_core::error::AsusFanError;
use asus_fan_core::state::{StateStore, DEFAULT_STATE_DIR};
use asus_fan_core::updater::{check_latest_release, run_self_update_via_installer};
use asus_fan_core::watcher::FanWatcher;
use asus_fan_core::APP_VERSION;
use clap::error::ErrorKind as ClapErrorKind;
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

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
        /// Include full 4-profile curve tables in JSON output.
        #[arg(long)]
        with_curves: bool,
    },
    /// Capture factory curves and generate Quiet/Balanced/Performance profiles.
    Setup,
    /// Save user mode and apply the resolved curve to hwmon.
    SetMode {
        /// Mode: factory, auto, quiet, balanced, or performance.
        mode: String,
    },
    /// Re-detect hwmon and reapply the saved mode.
    Sync,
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
    /// Download, verify, and run the latest release installer (root via sudo only).
    SelfUpdate(SelfUpdateArgs),
}

#[derive(Debug, Args)]
struct SelfUpdateArgs {}

#[derive(Debug, Serialize)]
struct WatchStopPayload<'a> {
    ok: bool,
    action: &'a str,
    status: &'a str,
}

#[derive(Debug, Serialize)]
struct ErrorPayload<'a> {
    ok: bool,
    error: &'a str,
    message: String,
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

fn print_json<T: Serialize>(value: &T) -> Result<(), AsusFanError> {
    let serialized = serde_json::to_string(value)
        .map_err(|err| AsusFanError::StateError(format!("Failed to serialize JSON: {err}")))?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{serialized}")?;
    Ok(())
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

fn execute(cli: Cli, euid: u32, sudo_user: Option<&str>) -> Result<(), AsusFanError> {
    enforce_sudo_privilege_boundary(euid, sudo_user, cli.state_dir.is_some())?;
    sanitize_process_env(euid, sudo_user);

    let env_dry = std::env::var("ASUS_FAN_DRY_RUN")
        .ok()
        .is_some_and(|v| v.trim() == "1");
    let dry_run = cli.dry_run || env_dry;
    let state_dir = resolve_state_dir(cli.state_dir);
    let controller = FanController::new(StateStore::new(state_dir), dry_run);

    match cli.command {
        Commands::Status { with_curves } => {
            let status = controller.status(with_curves);
            print_json(&status)
        }
        Commands::Setup => {
            let res = controller.setup()?;
            print_json(&res)
        }
        Commands::SetMode { mode } => {
            let res = controller.set_mode(&mode)?;
            print_json(&res)
        }
        Commands::Sync => {
            let res = controller.sync()?;
            print_json(&res)
        }
        Commands::Reset => {
            let res = controller.reset()?;
            print_json(&res)
        }
        Commands::Watch {
            debounce_ms,
            poll_ms,
        } => {
            let watcher = FanWatcher::new(
                controller,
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
            })
        }
        Commands::CheckUpdate => {
            let res = check_latest_release(APP_VERSION)?;
            print_json(&res)
        }
        Commands::SelfUpdate(_) => {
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
            let res = run_self_update_via_installer(APP_VERSION, user)?;
            print_json(&res)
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
        Err(err) => {
            let (kind, code) = error_kind_and_code(&err);
            emit_error_json(kind, err.to_string(), code)
        }
    }
}

/// Run `asusfanctl` using `std::env::args_os()`, effective UID, and `SUDO_USER`.
pub fn run() -> i32 {
    let euid = unsafe { libc::geteuid() } as u32;
    let sudo_user = std::env::var("SUDO_USER").ok();
    run_with(std::env::args_os(), euid, sudo_user.as_deref())
}
