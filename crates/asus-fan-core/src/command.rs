//! Bounded-output subprocess execution with non-blocking timeouts.

use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(crate) const MAX_CLI_OUTPUT_BYTES: u64 = 64 * 1024;

fn exited_from_sigpipe(status: ExitStatus) -> bool {
    status.signal() == Some(libc::SIGPIPE) || status.code() == Some(128 + libc::SIGPIPE)
}

/// Run a read-only CLI command, capturing at most `max_bytes` of stdout within `timeout`.
///
/// On timeout, wait failure, or an exited parent whose grandchild retains the inherited stdout FD
/// past `timeout`, returns `None` without blocking on the stdout reader thread.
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
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(max_bytes).read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let bytes = rx.recv_timeout(remaining).ok()?;
                let truncated = bytes.len() as u64 >= max_bytes;
                let decoded = String::from_utf8_lossy(&bytes);
                let trimmed = decoded.trim();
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
            &["-c", "(sleep 5) & exit 0"],
            Duration::from_millis(150),
            MAX_CLI_OUTPUT_BYTES,
        );
        let elapsed = started.elapsed();
        assert_eq!(out, None);
        assert!(
            elapsed < Duration::from_secs(1),
            "exited command blocked on grandchild stdout FD for {elapsed:?}"
        );
    }

    #[test]
    fn run_command_with_timeout_handles_multibyte_utf8_truncation() {
        // "aé" is 3 bytes (0x61, 0xC3, 0xA9); truncating at 2 bytes splits 'é'.
        let out = run_command_with_timeout(
            "sh",
            &["-c", "printf 'a\\303\\251'"],
            Duration::from_secs(5),
            2,
        );
        assert_eq!(out.as_deref(), Some("a\u{FFFD}"));
    }
}
