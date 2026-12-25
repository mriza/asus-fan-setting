//! Read-only detection and normalization of system power mode, plus profile resolution.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::error::AsusFanError;
use crate::hwmon::read_text_safe;

pub const USER_MODES: [&str; 7] = [
    "factory",
    "auto",
    "quiet",
    "balanced",
    "performance",
    "user1",
    "user2",
];
pub const MANUAL_PROFILE_NAMES: [&str; 5] = ["quiet", "balanced", "performance", "user1", "user2"];
pub const SYSTEM_POWER_MODES: [&str; 3] = ["quiet", "balanced", "performance"];

const QUIET_TOKENS: &[&str] = &[
    "power-saver",
    "powersave",
    "power save",
    "low-power",
    "quiet",
];
const PERF_TOKENS: &[&str] = &["performance", "overboost", "turbo", "throughput"];
const BALANCED_TOKENS: &[&str] = &["balanced"];

const CLI_TIMEOUT: Duration = Duration::from_secs(2);

/// Map KDE / tuned / platform-profile strings into `"quiet"`, `"balanced"`, or `"performance"`.
pub fn normalize_power_mode(raw: Option<&str>) -> &'static str {
    let Some(raw_str) = raw else {
        return "balanced";
    };
    let cleaned = raw_str.trim().to_lowercase();
    if cleaned.is_empty() {
        return "balanced";
    }

    if QUIET_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "quiet";
    }
    if PERF_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "performance";
    }
    if BALANCED_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "balanced";
    }
    "balanced"
}

fn default_sysfs_paths() -> Vec<PathBuf> {
    let base = Path::new("/sys/devices/platform/asus-nb-wmi/platform-profile");
    let mut paths = Vec::new();
    if base.is_dir() {
        if let Ok(entries) = fs::read_dir(base) {
            let mut matched: Vec<PathBuf> = entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    name.starts_with("platform-profile-")
                        .then(|| entry.path().join("profile"))
                })
                .collect();
            matched.sort();
            paths.extend(matched);
        }
    }
    paths.push(PathBuf::from("/sys/firmware/acpi/platform_profile"));
    paths
}

fn read_nonempty_trimmed(path: &Path) -> Option<String> {
    read_text_safe(path).filter(|s| !s.is_empty())
}

fn run_readonly_cli(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                let trimmed = out.trim();
                return (status.success() && !trimmed.is_empty()).then(|| trimmed.to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

/// Read the current system power mode strictly read-only. Returns `(mode, source)`.
pub fn read_system_power_mode(
    env: &HashMap<String, String>,
    platform_profile_paths: Option<&[PathBuf]>,
) -> (String, String) {
    if let Some(raw_override) = env
        .get("ASUS_FAN_POWER_MODE")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return (
            normalize_power_mode(Some(raw_override)).to_string(),
            "env:ASUS_FAN_POWER_MODE".to_string(),
        );
    }

    if let Some(file_override) = env
        .get("ASUS_FAN_PLATFORM_PROFILE_FILE")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let candidate = PathBuf::from(file_override);
        if let Some(text) = read_nonempty_trimmed(&candidate) {
            return (
                normalize_power_mode(Some(&text)).to_string(),
                candidate.display().to_string(),
            );
        }
    }

    let default_paths;
    let candidates: &[PathBuf] = match platform_profile_paths {
        Some(paths) => paths,
        None => {
            default_paths = default_sysfs_paths();
            &default_paths
        }
    };
    for path in candidates {
        if let Some(text) = read_nonempty_trimmed(path) {
            return (
                normalize_power_mode(Some(&text)).to_string(),
                path.display().to_string(),
            );
        }
    }

    for (program, args, label) in [
        ("tuned-adm", &["active"][..], "tuned-adm"),
        ("powerprofilesctl", &["get"][..], "powerprofilesctl"),
    ] {
        if let Some(out) = run_readonly_cli(program, args, CLI_TIMEOUT) {
            let value = if label == "tuned-adm" {
                out.split_once(':')
                    .map(|(_, rhs)| rhs.trim())
                    .unwrap_or(out.as_str())
            } else {
                out.as_str()
            };
            return (
                normalize_power_mode(Some(value)).to_string(),
                label.to_string(),
            );
        }
    }

    ("balanced".to_string(), "fallback:default".to_string())
}

/// Resolve active fan curve profile (`"factory"`, `"quiet"`, `"balanced"`, `"performance"`,
/// `"user1"`, or `"user2"`).
pub fn resolve_target_profile(
    user_mode: &str,
    system_power_mode: &str,
) -> Result<String, AsusFanError> {
    if !USER_MODES.contains(&user_mode) {
        return Err(AsusFanError::InvalidMode(format!(
            "Unknown user mode: {user_mode:?}"
        )));
    }
    if user_mode == "factory" {
        return Ok("factory".to_string());
    }
    if user_mode == "auto" {
        return Ok(normalize_power_mode(Some(system_power_mode)).to_string());
    }
    Ok(user_mode.to_string())
}

/// Human-readable label for a normalized system power mode.
pub fn display_power_mode_label(mode: &str) -> &'static str {
    match normalize_power_mode(Some(mode)) {
        "quiet" => "Power Save (quiet)",
        "balanced" => "Balanced",
        "performance" => "Performance",
        _ => "Balanced",
    }
}
