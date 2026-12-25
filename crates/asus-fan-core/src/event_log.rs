//! Bounded persistent backend event log (`events.log`) with dedicated `flock` locking.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::{DateTime, FixedOffset, Local, Offset, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::error::AsusFanError;

pub const MAX_LOG_ENTRIES: usize = 300;

/// Severity level for a persistent backend event entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// Single JSONL event record persisted in `<state_dir>/events.log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: LogLevel,
    pub source: String,
    pub action: String,
    pub message: String,
}

struct EventLockGuard {
    file: File,
}

impl Drop for EventLockGuard {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// Bounded JSONL event log backed by atomic writes under a dedicated `.events.lock`.
#[derive(Debug, Clone)]
pub struct EventLog {
    state_dir: PathBuf,
}

impl EventLog {
    /// Create a new `EventLog` rooted at `state_dir`.
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            state_dir: state_dir.into(),
        }
    }

    /// Path to the JSONL event log file (`<state_dir>/events.log`).
    pub fn log_file(&self) -> PathBuf {
        self.state_dir.join("events.log")
    }

    /// Path to the dedicated advisory lock file (`<state_dir>/.events.lock`).
    pub fn lock_file(&self) -> PathBuf {
        self.state_dir.join(".events.lock")
    }

    fn acquire_lock(&self) -> io::Result<EventLockGuard> {
        fs::create_dir_all(&self.state_dir)?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o644)
            .open(self.lock_file())?;
        let fd = file.as_raw_fd();
        loop {
            let rc = unsafe { libc::flock(fd, libc::LOCK_EX) };
            if rc == 0 {
                return Ok(EventLockGuard { file });
            }
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
    }

    fn write_atomic_0644(&self, bytes: &[u8]) -> io::Result<()> {
        let mut tmp = NamedTempFile::new_in(&self.state_dir)?;
        tmp.write_all(bytes)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))?;
        tmp.persist(self.log_file()).map_err(|err| err.error)?;
        Ok(())
    }

    fn try_append(
        &self,
        level: LogLevel,
        source: &str,
        action: &str,
        message: String,
    ) -> io::Result<()> {
        let _guard = self.acquire_lock()?;

        let mut lines: Vec<String> = match fs::read(self.log_file()) {
            Ok(bytes) => String::from_utf8_lossy(&bytes)
                .lines()
                .filter(|line| serde_json::from_str::<LogEntry>(line).is_ok())
                .map(str::to_string)
                .collect(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err),
        };

        let entry = LogEntry {
            timestamp: Utc::now().to_rfc3339(),
            level,
            source: source.to_string(),
            action: action.to_string(),
            message,
        };
        let serialized = serde_json::to_string(&entry).map_err(io::Error::other)?;
        lines.push(serialized);

        if lines.len() > MAX_LOG_ENTRIES {
            let excess = lines.len() - MAX_LOG_ENTRIES;
            lines.drain(..excess);
        }

        let mut payload = lines.join("\n");
        payload.push('\n');

        self.write_atomic_0644(payload.as_bytes())
    }

    /// Best-effort append of a new event entry, bounded to `MAX_LOG_ENTRIES`.
    /// Logs a warning to stderr on I/O failure and never panics or returns an error.
    pub fn append(&self, level: LogLevel, source: &str, action: &str, message: impl Into<String>) {
        if let Err(err) = self.try_append(level, source, action, message.into()) {
            let _ = writeln!(
                io::stderr(),
                "warning: failed to write event log {}: {err}",
                self.log_file().display()
            );
        }
    }

    /// Atomically truncate `events.log` to empty under `.events.lock` while preserving `0o644`.
    pub fn clear(&self) -> Result<(), AsusFanError> {
        let _guard = self.acquire_lock()?;
        self.write_atomic_0644(b"")?;
        Ok(())
    }

    /// Lock-free read of up to `limit` newest entries (newest first), skipping malformed lines.
    pub fn read_recent(&self, limit: usize) -> Vec<LogEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let Ok(bytes) = fs::read(self.log_file()) else {
            return Vec::new();
        };
        let raw = String::from_utf8_lossy(&bytes);
        raw.lines()
            .rev()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str::<LogEntry>(line).ok())
            .take(limit)
            .collect()
    }

    /// Return `(mtime, byte_len)` for change detection, or `None` if unreadable.
    pub fn file_stamp(&self) -> Option<(SystemTime, u64)> {
        let meta = fs::metadata(self.log_file()).ok()?;
        let modified = meta.modified().ok()?;
        Some((modified, meta.len()))
    }
}

/// Format an RFC 3339 timestamp string using a fixed UTC offset as `YYYY-MM-DD HH:MM:SS`.
/// Returns the original input unchanged if it cannot be parsed as RFC 3339.
pub fn format_timestamp_with_offset(rfc3339: &str, offset: FixedOffset) -> String {
    let Ok(dt) = DateTime::parse_from_rfc3339(rfc3339) else {
        return rfc3339.to_string();
    };
    dt.with_timezone(&offset)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// Format an RFC 3339 timestamp string in the system's local timezone at that instant.
/// Returns the original input unchanged if it cannot be parsed as RFC 3339.
pub fn format_timestamp_local(rfc3339: &str) -> String {
    let Ok(dt) = DateTime::parse_from_rfc3339(rfc3339) else {
        return rfc3339.to_string();
    };
    let offset = Local.offset_from_utc_datetime(&dt.naive_utc()).fix();
    format_timestamp_with_offset(rfc3339, offset)
}
