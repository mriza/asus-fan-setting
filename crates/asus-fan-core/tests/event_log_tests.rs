use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Barrier};
use std::thread;

use asus_fan_core::event_log::{EventLog, LogEntry, LogLevel, MAX_LOG_ENTRIES};
use chrono::DateTime;
use tempfile::TempDir;

#[test]
fn append_and_read_recent_orders_newest_first_and_sets_0644() {
    let tmp = TempDir::new().unwrap();
    let log = EventLog::new(tmp.path());

    assert_eq!(log.log_file(), tmp.path().join("events.log"));
    assert_eq!(log.lock_file(), tmp.path().join(".events.lock"));

    log.append(LogLevel::Info, "cli", "setup", "Initial setup completed");
    log.append(LogLevel::Warn, "watch", "sync", "Retrying hwmon discovery");
    log.append(
        LogLevel::Error,
        "gui",
        "save-profile",
        "Curve point below factory floor",
    );

    let entries = log.read_recent(10);
    assert_eq!(entries.len(), 3);

    assert_eq!(entries[0].level, LogLevel::Error);
    assert_eq!(entries[0].source, "gui");
    assert_eq!(entries[0].action, "save-profile");
    assert_eq!(entries[0].message, "Curve point below factory floor");

    assert_eq!(entries[1].level, LogLevel::Warn);
    assert_eq!(entries[1].source, "watch");
    assert_eq!(entries[1].action, "sync");
    assert_eq!(entries[1].message, "Retrying hwmon discovery");

    assert_eq!(entries[2].level, LogLevel::Info);
    assert_eq!(entries[2].source, "cli");
    assert_eq!(entries[2].action, "setup");
    assert_eq!(entries[2].message, "Initial setup completed");

    for entry in &entries {
        assert!(
            DateTime::parse_from_rfc3339(&entry.timestamp).is_ok(),
            "timestamp should be valid RFC 3339: {}",
            entry.timestamp
        );
    }

    assert_eq!(log.read_recent(2).len(), 2);
    assert!(log.read_recent(0).is_empty());

    let mode = fs::metadata(log.log_file()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
}

#[test]
fn append_rotates_at_max_log_entries() {
    let tmp = TempDir::new().unwrap();
    let log = EventLog::new(tmp.path());

    let total = MAX_LOG_ENTRIES + 25;
    for i in 0..total {
        log.append(LogLevel::Info, "watch", "sync", format!("msg-{i:03}"));
    }

    let entries = log.read_recent(500);
    assert_eq!(entries.len(), MAX_LOG_ENTRIES);
    assert_eq!(entries[0].message, format!("msg-{:03}", total - 1));
    assert_eq!(entries[MAX_LOG_ENTRIES - 1].message, "msg-025");
}

#[test]
fn read_recent_skips_malformed_lines_and_handles_missing_file() {
    let tmp = TempDir::new().unwrap();
    let log = EventLog::new(tmp.path());

    assert!(log.read_recent(10).is_empty());

    let first = serde_json::to_string(&LogEntry {
        timestamp: "2026-12-25T08:00:00Z".to_string(),
        level: LogLevel::Info,
        source: "cli".to_string(),
        action: "set-mode".to_string(),
        message: "Switched to auto".to_string(),
    })
    .unwrap();
    let second = serde_json::to_string(&LogEntry {
        timestamp: "2026-12-25T08:01:00Z".to_string(),
        level: LogLevel::Warn,
        source: "watch".to_string(),
        action: "sync".to_string(),
        message: "Recovered".to_string(),
    })
    .unwrap();

    let raw = format!("{first}\n{{not valid json\n\n{second}\ntruncated{{\n");
    fs::write(log.log_file(), raw).unwrap();

    let entries = log.read_recent(10);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].message, "Recovered");
    assert_eq!(entries[1].message, "Switched to auto");
}

#[test]
fn file_stamp_changes_on_append() {
    let tmp = TempDir::new().unwrap();
    let log = EventLog::new(tmp.path());

    assert_eq!(log.file_stamp(), None);

    log.append(LogLevel::Info, "cli", "setup", "First entry");
    let stamp1 = log.file_stamp().expect("stamp should exist after write");

    log.append(LogLevel::Info, "cli", "set-mode", "Second entry");
    let stamp2 = log
        .file_stamp()
        .expect("stamp should exist after second write");

    assert_ne!(stamp1, stamp2);
}

#[test]
fn concurrent_appends_under_events_lock_preserve_all_entries() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().to_path_buf();
    let thread_count = 6;
    let per_thread = 10;
    let barrier = Arc::new(Barrier::new(thread_count));

    let mut handles = Vec::with_capacity(thread_count);
    for tid in 0..thread_count {
        let dir = state_dir.clone();
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let log = EventLog::new(dir);
            b.wait();
            for seq in 0..per_thread {
                log.append(LogLevel::Info, "worker", "test", format!("t{tid}-s{seq}"));
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    let log = EventLog::new(&state_dir);
    let raw = fs::read_to_string(log.log_file()).unwrap();
    let non_empty_lines: Vec<&str> = raw.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(non_empty_lines.len(), thread_count * per_thread);
    for line in &non_empty_lines {
        assert!(
            serde_json::from_str::<LogEntry>(line).is_ok(),
            "invalid JSONL line: {line}"
        );
    }

    let entries = log.read_recent(100);
    assert_eq!(entries.len(), thread_count * per_thread);
    let messages: HashSet<String> = entries.into_iter().map(|e| e.message).collect();
    assert_eq!(messages.len(), thread_count * per_thread);
}

#[test]
fn append_on_unwritable_path_degrades_gracefully() {
    let tmp = TempDir::new().unwrap();
    let blocker = tmp.path().join("regular_file");
    fs::write(&blocker, "not a directory").unwrap();

    let log = EventLog::new(&blocker);
    log.append(LogLevel::Error, "cli", "setup", "Should not panic");
    assert_eq!(log.file_stamp(), None);
}
