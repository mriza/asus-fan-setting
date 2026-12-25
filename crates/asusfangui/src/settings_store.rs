//! Persistent user-local GUI preferences (`settings.json`) with atomic writes.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 2;
pub const MIN_POLL_INTERVAL_SECS: u64 = 1;
pub const MAX_POLL_INTERVAL_SECS: u64 = 30;
pub const POLL_PRESETS: [u64; 5] = [1, 2, 3, 5, 10];

const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// User-local preferences persisted in `$XDG_CONFIG_HOME/asusfangui/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuiSettings {
    pub version: u32,
    pub poll_interval_secs: u64,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_SCHEMA_VERSION,
            poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
        }
    }
}

fn clamp_poll_interval(secs: u64) -> u64 {
    secs.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS)
}

/// Resolve `$XDG_CONFIG_HOME/asusfangui/settings.json` (if non-empty and absolute),
/// falling back to `$HOME/.config/asusfangui/settings.json`.
pub fn resolve_settings_path() -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        let xdg_path = PathBuf::from(xdg);
        if !xdg_path.as_os_str().is_empty() && xdg_path.is_absolute() {
            return Some(xdg_path.join("asusfangui").join("settings.json"));
        }
    }
    let home = env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("asusfangui")
            .join("settings.json"),
    )
}

/// Load GUI settings from `path`, returning defaults when missing or corrupt
/// and clamping `poll_interval_secs` into `1..=30`.
pub fn load_settings(path: &Path) -> GuiSettings {
    let Ok(raw) = fs::read_to_string(path) else {
        return GuiSettings::default();
    };
    let Ok(mut settings) = serde_json::from_str::<GuiSettings>(&raw) else {
        return GuiSettings::default();
    };
    settings.poll_interval_secs = clamp_poll_interval(settings.poll_interval_secs);
    settings
}

/// Atomically persist GUI settings to `path` with mode `0644`, clamping `poll_interval_secs`.
pub fn save_settings(path: &Path, settings: &GuiSettings) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let normalized = GuiSettings {
        version: settings.version,
        poll_interval_secs: clamp_poll_interval(settings.poll_interval_secs),
    };
    let mut payload = serde_json::to_string_pretty(&normalized).map_err(io::Error::other)?;
    payload.push('\n');

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("settings.json");
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let mut tmp_path = None;
    let mut tmp_file = None;
    for attempt in 0u32..16 {
        let candidate = parent.join(format!(".{file_name}.{pid}.{nanos}.{attempt}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&candidate)
        {
            Ok(file) => {
                tmp_path = Some(candidate);
                tmp_file = Some(file);
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    let (Some(tmp_path), Some(mut tmp_file)) = (tmp_path, tmp_file) else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to create unique temporary settings file",
        ));
    };

    let write_result = (|| -> io::Result<()> {
        tmp_file.write_all(payload.as_bytes())?;
        tmp_file.flush()?;
        tmp_file.sync_all()?;
        tmp_file.set_permissions(fs::Permissions::from_mode(0o644))?;
        Ok(())
    })();

    drop(tmp_file);

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}
