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
pub fn filter_entries(entries: &[LogEntry], filter: LogFilter) -> Vec<&LogEntry> {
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

/// Format filtered event log entries as plain-text lines for clipboard copy.
pub fn format_entries_for_copy(entries: &[&LogEntry], fmt_ts: impl Fn(&str) -> String) -> String {
    entries
        .iter()
        .map(|entry| {
            let level = match entry.level {
                LogLevel::Info => "INFO",
                LogLevel::Warn => "WARN",
                LogLevel::Error => "ERROR",
            };
            format!(
                "{} [{level}] {} {}: {}",
                fmt_ts(&entry.timestamp),
                entry.source,
                entry.action,
                entry.message
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Return `true` when the `Clear` button should be enabled.
/// Keeps `Clear` enabled if the log file on disk is non-empty even when zero entries parsed.
pub fn can_clear_logs(entries_empty: bool, file_len: Option<u64>, clearing: bool) -> bool {
    !clearing && (!entries_empty || file_len.is_some_and(|n| n > 0))
}
