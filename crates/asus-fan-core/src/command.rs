//! Bounded-output subprocess execution with non-blocking timeouts.

use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub(crate) const MAX_CLI_OUTPUT_BYTES: u64 = 64 * 1024;

fn exited_from_sigpipe(status: ExitStatus) -> bool {
    status.signal() == Some(libc::SIGPIPE) || status.code() == Some(128 + libc::SIGPIPE)
}

/// Run a read-only CLI command, capturing at most `max_bytes` of stdout within `timeout`.
///
/// On timeout or wait failure, kills and reaps the direct child without joining the stdout
/// reader thread so a grandchild retaining the inherited stdout FD cannot block the caller.
pub(crate) fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
    max_bytes: u64,
) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.take(max_bytes).read_to_string(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                let truncated = out.len() as u64 >= max_bytes;
                let trimmed = out.trim();
                let ok = status.success() || (truncated && exited_from_sigpipe(status));
                return (ok && !trimmed.is_empty()).then(|| trimmed.to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_with_timeout_caps_output_at_max_bytes() {
        let out = run_command_with_timeout(
            "sh",
            &["-c", "head -c 200000 /dev/zero | tr '\\0' a"],
            Duration::from_secs(5),
            1024,
        )
        .expect("command output should be capped and returned");
        assert_eq!(out.len(), 1024);
        assert!(out.bytes().all(|b| b == b'a'));
    }

    #[test]
    fn run_command_with_timeout_does_not_hang_on_grandchild_fd() {
        let started = Instant::now();
        let out = run_command_with_timeout(
            "sh",
            &["-c", "(sleep 5) & sleep 5"],
            Duration::from_millis(100),
            MAX_CLI_OUTPUT_BYTES,
        );
        let elapsed = started.elapsed();
        assert_eq!(out, None);
        assert!(
            elapsed < Duration::from_secs(1),
            "timed-out command blocked on grandchild stdout FD for {elapsed:?}"
        );
    }
}
