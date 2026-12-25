//! Pure filtering, alert badge, and timestamp formatting helpers for the Logs window.

use asus_fan_core::event_log::{LogEntry, LogLevel};

/// Active filter selection for the backend event log viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilter {
    All,
    WarningsAndErrors,
    ProfileChanges,
}

/// Filter event log entries while preserving their newest-first ordering.
pub fn filter_entries<'a>(entries: &'a [LogEntry], filter: LogFilter) -> Vec<&'a LogEntry> {
    entries
        .iter()
        .filter(|entry| match filter {
            LogFilter::All => true,
            LogFilter::WarningsAndErrors => matches!(entry.level, LogLevel::Warn | LogLevel::Error),
            LogFilter::ProfileChanges => matches!(
                entry.action.as_str(),
                "setup" | "set-mode" | "sync" | "reset" | "save-profile" | "self-update"
            ),
        })
        .collect()
}

/// Return the alert badge level for the newest event entry (`Warn` or `Error` only).
pub fn latest_alert_level(entries: &[LogEntry]) -> Option<LogLevel> {
    match entries.first()?.level {
        LogLevel::Warn => Some(LogLevel::Warn),
        LogLevel::Error => Some(LogLevel::Error),
        LogLevel::Info => None,
    }
}

/// Format an RFC 3339 timestamp prefix as `YYYY-MM-DD HH:MM:SS`.
/// Returns the input unchanged if it does not start with a valid timestamp prefix.
pub fn format_timestamp_short(rfc3339: &str) -> String {
    let bytes = rfc3339.as_bytes();
    if bytes.len() < 19 {
        return rfc3339.to_string();
    }
    let digits_at = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    let sep_ok = bytes[4] == b'-'
        && bytes[7] == b'-'
        && matches!(bytes[10], b'T' | b't' | b' ')
        && bytes[13] == b':'
        && bytes[16] == b':';
    if sep_ok
        && digits_at(0..4)
        && digits_at(5..7)
        && digits_at(8..10)
        && digits_at(11..13)
        && digits_at(14..16)
        && digits_at(17..19)
    {
        format!("{} {}", &rfc3339[..10], &rfc3339[11..19])
    } else {
        rfc3339.to_string()
    }
}
