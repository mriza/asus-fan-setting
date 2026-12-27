//! Dynamic detection and safe sysfs I/O for ASUS custom fan curve hwmon devices.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AsusFanError;
use crate::fs_util::parse_pwm_channel;

pub const POINT_COUNT: usize = 8;

/// Resolved sysfs hwmon directories, detected temperature scale, and PWM channels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwmonDevice {
    pub curve_dir: PathBuf,
    pub rpm_dir: Option<PathBuf>,
    pub temp_scale: i32,
    pub channels: Vec<String>,
}

/// Snapshot of a single fan RPM sensor from the companion `asus` hwmon directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanSensor {
    pub index: u32,
    pub channel: String,
    pub label: String,
    pub rpm: Option<i32>,
}

/// Read and trim a UTF-8 sysfs text file, returning `None` on any I/O error.
pub fn read_text_safe(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn parse_ascii_uint(raw: &str) -> Option<u32> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok()
}

fn parse_hwmon_index(name: &str) -> Option<u32> {
    name.strip_prefix("hwmon").and_then(parse_ascii_uint)
}

fn parse_pwm_enable_index(name: &str) -> Option<u32> {
    name.strip_prefix("pwm")
        .and_then(|s| s.strip_suffix("_enable"))
        .and_then(parse_ascii_uint)
}

fn parse_fan_input_index(name: &str) -> Option<u32> {
    name.strip_prefix("fan")
        .and_then(|s| s.strip_suffix("_input"))
        .and_then(parse_ascii_uint)
}

fn default_fan_label(idx: u32) -> String {
    match idx {
        1 => "cpu".to_string(),
        2 => "gpu".to_string(),
        3 => "mid".to_string(),
        n => format!("fan{n}"),
    }
}

/// List `hwmon<N>` subdirectories sorted numerically by index, then lexicographically by name.
pub fn sorted_hwmon_dirs(hwmon_root: &Path) -> Vec<PathBuf> {
    if !hwmon_root.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(hwmon_root) else {
        return Vec::new();
    };

    let mut dirs: Vec<(u32, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let idx = parse_hwmon_index(&name).unwrap_or(u32::MAX);
        dirs.push((idx, name, path));
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    dirs.into_iter().map(|(_, _, path)| path).collect()
}

fn channel_has_required_files(directory: &Path, channel: &str) -> bool {
    if !directory.join(format!("{channel}_enable")).is_file() {
        return false;
    }
    for idx in 1..=POINT_COUNT {
        if !directory
            .join(format!("{channel}_auto_point{idx}_temp"))
            .is_file()
        {
            return false;
        }
        if !directory
            .join(format!("{channel}_auto_point{idx}_pwm"))
            .is_file()
        {
            return false;
        }
    }
    true
}

/// Detect all complete `pwm<N>` 8-point curve channels in an hwmon directory, sorted numerically.
pub fn detect_channels(dir: &Path) -> Vec<String> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut found: Vec<(u32, String)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(idx) = parse_pwm_enable_index(&name) {
            let ch = format!("pwm{idx}");
            if channel_has_required_files(dir, &ch) {
                found.push((idx, ch));
            }
        }
    }
    found.sort_by_key(|(idx, _)| *idx);
    found.into_iter().map(|(_, ch)| ch).collect()
}

/// Validate and sort `pwm<N>` channel names numerically.
pub fn sort_channel_names(channels: &[String]) -> Result<Vec<String>, AsusFanError> {
    let mut parsed: Vec<(u32, String)> = Vec::with_capacity(channels.len());
    for ch in channels {
        let Some(idx) = parse_pwm_channel(ch) else {
            return Err(AsusFanError::InvalidCurve(format!(
                "Invalid fan channel: {ch:?}"
            )));
        };
        parsed.push((idx, ch.clone()));
    }
    parsed.sort_by_key(|(idx, _)| *idx);
    Ok(parsed.into_iter().map(|(_, ch)| ch).collect())
}

fn detect_temp_scale(curve_dir: &Path, first_channel: &str) -> Result<i32, AsusFanError> {
    let filename = format!("{first_channel}_auto_point1_temp");
    let raw = read_text_safe(&curve_dir.join(&filename)).ok_or_else(|| {
        AsusFanError::HwmonNotFound(format!(
            "Unable to read {filename} in {}",
            curve_dir.display()
        ))
    })?;
    let val = raw.parse::<i32>().map_err(|_| {
        AsusFanError::HwmonNotFound(format!(
            "Invalid temperature value in {}: {raw:?}",
            curve_dir.display()
        ))
    })?;
    Ok(if val < 1000 { 1 } else { 1000 })
}

fn has_any_fan_input(directory: &Path) -> bool {
    let Ok(entries) = fs::read_dir(directory) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        parse_fan_input_index(&name).is_some()
    })
}

fn discover_rpm_dir(hwmon_root: &Path, env: &HashMap<String, String>) -> Option<PathBuf> {
    if let Some(override_dir) = env
        .get("ASUS_FAN_RPM_HWMON_DIR")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let candidate = PathBuf::from(override_dir);
        return candidate.is_dir().then_some(candidate);
    }

    sorted_hwmon_dirs(hwmon_root).into_iter().find(|entry| {
        read_text_safe(&entry.join("name")).as_deref() == Some("asus") && has_any_fan_input(entry)
    })
}

/// Detect the active `asus_custom_fan_curve` hwmon directory, channels, and optional RPM hwmon.
pub fn discover_hwmon(
    hwmon_root: &Path,
    env: &HashMap<String, String>,
) -> Result<HwmonDevice, AsusFanError> {
    if let Some(override_dir) = env
        .get("ASUS_FAN_HWMON_DIR")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let curve_dir = PathBuf::from(override_dir);
        let channels = detect_channels(&curve_dir);
        if !curve_dir.is_dir() || channels.is_empty() {
            return Err(AsusFanError::HwmonNotFound(format!(
                "Invalid or incomplete hwmon override directory: {}",
                curve_dir.display()
            )));
        }
        let temp_scale = detect_temp_scale(&curve_dir, &channels[0])?;
        let rpm_dir = discover_rpm_dir(hwmon_root, env);
        return Ok(HwmonDevice {
            curve_dir,
            rpm_dir,
            temp_scale,
            channels,
        });
    }

    for entry in sorted_hwmon_dirs(hwmon_root) {
        if read_text_safe(&entry.join("name")).as_deref() != Some("asus_custom_fan_curve") {
            continue;
        }
        let channels = detect_channels(&entry);
        if channels.is_empty() {
            continue;
        }
        let temp_scale = detect_temp_scale(&entry, &channels[0])?;
        let rpm_dir = discover_rpm_dir(hwmon_root, env);
        return Ok(HwmonDevice {
            curve_dir: entry,
            rpm_dir,
            temp_scale,
            channels,
        });
    }

    Err(AsusFanError::HwmonNotFound(
        "No 'asus_custom_fan_curve' hwmon directory with 8-point pwm curve files was found."
            .to_string(),
    ))
}

fn validate_channel(channel: &str, device: Option<&HwmonDevice>) -> Result<(), AsusFanError> {
    if parse_pwm_channel(channel).is_none() {
        return Err(AsusFanError::InvalidCurve(format!(
            "Invalid fan channel: {channel:?}"
        )));
    }
    if let Some(dev) = device {
        if !dev.channels.iter().any(|c| c == channel) {
            return Err(AsusFanError::InvalidCurve(format!(
                "Fan channel {channel:?} not available on device (detected: {:?})",
                dev.channels
            )));
        }
    }
    Ok(())
}

/// Read 8 `(temp_c, pwm)` points from sysfs for the given channel.
pub fn read_channel_curve(
    device: &HwmonDevice,
    channel: &str,
) -> Result<Vec<(i32, i32)>, AsusFanError> {
    validate_channel(channel, Some(device))?;
    let mut points = Vec::with_capacity(POINT_COUNT);
    for idx in 1..=POINT_COUNT {
        let temp_path = device
            .curve_dir
            .join(format!("{channel}_auto_point{idx}_temp"));
        let pwm_path = device
            .curve_dir
            .join(format!("{channel}_auto_point{idx}_pwm"));
        let (Some(temp_raw), Some(pwm_raw)) =
            (read_text_safe(&temp_path), read_text_safe(&pwm_path))
        else {
            return Err(AsusFanError::HwmonNotFound(format!(
                "Failed to read point {idx} of channel {channel} in {}",
                device.curve_dir.display()
            )));
        };
        let temp_val = temp_raw.parse::<i32>().map_err(|_| {
            AsusFanError::HwmonNotFound(format!(
                "Invalid temp value in {}: {temp_raw:?}",
                temp_path.display()
            ))
        })?;
        let pwm_val = pwm_raw.parse::<i32>().map_err(|_| {
            AsusFanError::HwmonNotFound(format!(
                "Invalid pwm value in {}: {pwm_raw:?}",
                pwm_path.display()
            ))
        })?;
        points.push((temp_val / device.temp_scale, pwm_val));
    }
    Ok(points)
}

/// Read `pwm*_enable` value for the given channel.
pub fn read_enable(device: &HwmonDevice, channel: &str) -> Result<i32, AsusFanError> {
    validate_channel(channel, Some(device))?;
    let path = device.curve_dir.join(format!("{channel}_enable"));
    let raw = read_text_safe(&path).ok_or_else(|| {
        AsusFanError::HwmonNotFound(format!(
            "Failed to read {channel}_enable in {}",
            device.curve_dir.display()
        ))
    })?;
    raw.parse::<i32>().map_err(|_| {
        AsusFanError::HwmonNotFound(format!(
            "Invalid enable value in {}: {raw:?}",
            path.display()
        ))
    })
}

/// Dynamically read all `fan<N>_input` RPM values and labels from the companion `asus` hwmon.
pub fn read_fan_sensors(device: &HwmonDevice) -> Vec<FanSensor> {
    let Some(rpm_dir) = device.rpm_dir.as_deref() else {
        return Vec::new();
    };
    if !rpm_dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(rpm_dir) else {
        return Vec::new();
    };

    let mut found: Vec<(u32, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(idx) = parse_fan_input_index(&name) {
            found.push((idx, entry.path()));
        }
    }
    found.sort_by_key(|(idx, _)| *idx);

    found
        .into_iter()
        .map(|(idx, input_path)| {
            let label = read_text_safe(&rpm_dir.join(format!("fan{idx}_label")))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{}_fan", default_fan_label(idx)));
            let rpm = read_text_safe(&input_path).and_then(|s| s.parse::<i32>().ok());
            FanSensor {
                index: idx,
                channel: format!("pwm{idx}"),
                label,
                rpm,
            }
        })
        .collect()
}

/// Map pre-scanned `FanSensor` entries to `"cpu"`, `"gpu"`, `"mid"`, or `"fan<N>"` RPM slots.
pub fn fan_rpm_from_sensors(sensors: &[FanSensor]) -> BTreeMap<String, Option<i32>> {
    let mut result = BTreeMap::from([("cpu".to_string(), None), ("gpu".to_string(), None)]);
    for sensor in sensors {
        result.insert(default_fan_label(sensor.index), sensor.rpm);
    }
    result
}

/// Read CPU/GPU (and optional Mid/extra) RPM from the companion `asus` hwmon directory.
pub fn read_fan_rpm(device: &HwmonDevice) -> BTreeMap<String, Option<i32>> {
    if device.rpm_dir.is_none() {
        return fan_rpm_from_sensors(&[]);
    }
    fan_rpm_from_sensors(&read_fan_sensors(device))
}

/// Write `"3\n"` to `pwm*_enable` to reset kernel custom curve buffers back to factory.
pub fn reset_channel_to_factory_buffer(
    device: &HwmonDevice,
    channel: &str,
    dry_run: bool,
) -> Result<(), AsusFanError> {
    validate_channel(channel, Some(device))?;
    if dry_run {
        return Ok(());
    }
    fs::write(device.curve_dir.join(format!("{channel}_enable")), "3\n").map_err(|exc| {
        AsusFanError::FactoryResetRefused(format!(
            "Kernel refused factory buffer reset ({channel}_enable=3): {exc}"
        ))
    })
}

/// Write all 8 `(temp_c, pwm)` points to sysfs strictly before updating `pwm*_enable`.
pub fn write_channel_curve(
    device: &HwmonDevice,
    channel: &str,
    points: &[(i32, i32)],
    enable: i32,
    dry_run: bool,
) -> Result<(), AsusFanError> {
    validate_channel(channel, Some(device))?;
    if enable != 1 && enable != 2 {
        return Err(AsusFanError::InvalidCurve(format!(
            "Invalid enable value: {enable} (must be 1 or 2)"
        )));
    }
    if points.len() != POINT_COUNT {
        return Err(AsusFanError::InvalidCurve(format!(
            "Curve {channel} must have {POINT_COUNT} points, got {}",
            points.len()
        )));
    }
    if dry_run {
        return Ok(());
    }

    for (idx, &(temp_c, pwm_val)) in (1..=POINT_COUNT).zip(points.iter()) {
        fs::write(
            device
                .curve_dir
                .join(format!("{channel}_auto_point{idx}_temp")),
            format!("{}\n", temp_c * device.temp_scale),
        )?;
        fs::write(
            device
                .curve_dir
                .join(format!("{channel}_auto_point{idx}_pwm")),
            format!("{pwm_val}\n"),
        )?;
    }

    fs::write(
        device.curve_dir.join(format!("{channel}_enable")),
        format!("{enable}\n"),
    )?;
    Ok(())
}
