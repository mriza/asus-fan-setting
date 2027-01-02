//! Privileged CLI dispatch, executable/icon resolution, detached relaunch, and
//! disconnect-safe background worker bridge.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use asus_fan_core::installer::{current_install_origin, InstallOrigin};
use gpui::BackgroundExecutor;

const SYSTEM_CTL_BIN: &str = "/usr/bin/asusfanctl";
const MANUAL_CTL_BIN: &str = "/usr/local/bin/asusfanctl";
const SYSTEM_GUI_BIN: &str = "/usr/bin/asusfangui";
const MANUAL_GUI_BIN: &str = "/usr/local/bin/asusfangui";
const SYSTEM_ICON_PATH: &str = "/usr/share/icons/hicolor/128x128/apps/asusfangui.png";
const MANUAL_ICON_PATH: &str = "/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png";
const BUNDLED_ICON_PNG: &[u8] = include_bytes!("../../../assets/asus-icon.png");

/// Returned when a background worker thread panics or exits without sending a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerDisconnected;

impl std::fmt::Display for WorkerDisconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("background task stopped unexpectedly")
    }
}

/// Spawn a named worker thread and return a receiver yielding its result.
/// If thread spawning fails, the sender is dropped immediately so awaiting returns
/// `Err(WorkerDisconnected)` without hanging.
pub(crate) fn spawn_blocking_task<T: Send + 'static>(
    thread_name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || {
            let _ = tx.send(work());
        });
    rx
}

/// Poll `rx` on `executor` until a value arrives or the worker disconnects.
pub(crate) async fn await_blocking_task<T: Send + 'static>(
    rx: mpsc::Receiver<T>,
    executor: &BackgroundExecutor,
    poll_interval: Duration,
) -> Result<T, WorkerDisconnected> {
    loop {
        match rx.try_recv() {
            Ok(value) => return Ok(value),
            Err(mpsc::TryRecvError::Empty) => {
                executor.timer(poll_interval).await;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(WorkerDisconnected);
            }
        }
    }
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

/// Return the default `asusfanctl` executable path for the given installation origin.
pub fn default_ctl_bin_for_origin(origin: InstallOrigin) -> &'static str {
    match origin {
        InstallOrigin::SystemPackage => SYSTEM_CTL_BIN,
        InstallOrigin::ManualTarball => MANUAL_CTL_BIN,
    }
}

/// Build the `sudo -n` command vector for `origin` with an explicit override value.
pub fn build_privileged_cmd_with_origin_and_override(
    args: &[&str],
    origin: InstallOrigin,
    override_cmd: Option<&str>,
) -> Vec<String> {
    let base_cmd = override_cmd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(split_command_tokens)
        .filter(|tokens| !tokens.is_empty())
        .unwrap_or_else(|| vec![default_ctl_bin_for_origin(origin).to_string()]);

    let mut cmd = Vec::with_capacity(2 + base_cmd.len() + args.len());
    cmd.push("sudo".to_string());
    cmd.push("-n".to_string());
    cmd.extend(base_cmd);
    cmd.extend(args.iter().map(|s| s.to_string()));
    cmd
}

/// Build the `sudo -n` command vector with an explicit `ASUS_FAN_CTL_CMD` override value,
/// defaulting to the manual tarball CLI path.
pub fn build_privileged_cmd_with_override(
    args: &[&str],
    override_cmd: Option<&str>,
) -> Vec<String> {
    build_privileged_cmd_with_origin_and_override(args, InstallOrigin::ManualTarball, override_cmd)
}

/// Build the `sudo -n` command vector, honoring `ASUS_FAN_CTL_CMD` when set.
pub fn build_privileged_cmd(args: &[&str]) -> Vec<String> {
    let override_cmd = env::var("ASUS_FAN_CTL_CMD").ok();
    build_privileged_cmd_with_origin_and_override(
        args,
        current_install_origin(),
        override_cmd.as_deref(),
    )
}

/// Return the expected system-wide GUI binary path for the current install origin.
pub fn installed_gui_path() -> Option<PathBuf> {
    let path = match current_install_origin() {
        InstallOrigin::SystemPackage => SYSTEM_GUI_BIN,
        InstallOrigin::ManualTarball => MANUAL_GUI_BIN,
    };
    Some(PathBuf::from(path))
}

/// Return the first existing system-wide app icon path in origin-preferred order.
pub fn installed_icon_path_for_origin(origin: InstallOrigin) -> Option<PathBuf> {
    let candidates = match origin {
        InstallOrigin::SystemPackage => [SYSTEM_ICON_PATH, MANUAL_ICON_PATH],
        InstallOrigin::ManualTarball => [MANUAL_ICON_PATH, SYSTEM_ICON_PATH],
    };
    candidates
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .map(PathBuf::from)
}

/// Return the first existing system-wide app icon path for the current install origin.
pub fn installed_icon_path() -> Option<PathBuf> {
    installed_icon_path_for_origin(current_install_origin())
}

/// Resolve the GUI executable path for `origin`, falling back to `env::current_exe()`.
pub fn resolve_gui_executable_for_origin(origin: InstallOrigin) -> Option<PathBuf> {
    let preferred = match origin {
        InstallOrigin::SystemPackage => SYSTEM_GUI_BIN,
        InstallOrigin::ManualTarball => MANUAL_GUI_BIN,
    };
    let candidate = PathBuf::from(preferred);
    if candidate.is_file() {
        Some(candidate)
    } else {
        env::current_exe().ok()
    }
}

/// Resolve the GUI executable path for the current install origin.
pub fn resolve_gui_executable() -> Option<PathBuf> {
    resolve_gui_executable_for_origin(current_install_origin())
}

/// Load the app icon from the system hicolor directory or fall back to the embedded PNG.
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

/// Spawn the installed `asusfangui` (or current exe) detached in a new session (`setsid`).
pub fn spawn_detached_self() -> Result<(), io::Error> {
    let target = resolve_gui_executable().ok_or_else(|| {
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

fn format_output_result(output: Output) -> Result<String, String> {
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

pub fn run_privileged_cmd(args: &[&str]) -> Result<String, String> {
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

pub fn format_command_error(prefix: &str, raw: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
        if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
            return format!("{prefix}: {msg}");
        }
    }
    format!("{prefix}: {raw}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn spawn_blocking_task_disconnects_on_panic() {
        let rx = spawn_blocking_task("test-panic-worker", || -> i32 {
            panic!("intentional worker panic");
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        let result: Result<i32, WorkerDisconnected> = loop {
            match rx.try_recv() {
                Ok(v) => break Ok(v),
                Err(mpsc::TryRecvError::Disconnected) => break Err(WorkerDisconnected),
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for panicked worker disconnect"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
            }
        };

        assert_eq!(result, Err(WorkerDisconnected));
    }

    #[test]
    fn spawn_blocking_task_returns_value() {
        let rx = spawn_blocking_task("test-ok-worker", || 42usize);
        let val = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker value");
        assert_eq!(val, 42);
    }
}
