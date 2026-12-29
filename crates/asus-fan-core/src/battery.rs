//! Standard Linux power-supply battery charge threshold support.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::AsusFanError;

pub const MIN_BATTERY_CHARGE_LIMIT: u8 = 40;
pub const MAX_BATTERY_CHARGE_LIMIT: u8 = 100;

const CHARGE_CONTROL_END_THRESHOLD: &str = "charge_control_end_threshold";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryChargeStatus {
    pub supported_batteries: usize,
    pub current_threshold: Option<u8>,
    pub saved_threshold: Option<u8>,
}

fn threshold_paths(power_supply_root: &Path) -> Result<Vec<PathBuf>, AsusFanError> {
    let entries = match fs::read_dir(power_supply_root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };

    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        let device_path = entry.path();
        match fs::metadata(&device_path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => continue,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        }

        let threshold_path = device_path.join(CHARGE_CONTROL_END_THRESHOLD);
        match fs::metadata(&threshold_path) {
            Ok(metadata) if metadata.is_file() => paths.push(threshold_path),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    paths.sort();
    Ok(paths)
}

fn read_threshold(path: &Path) -> Result<u8, AsusFanError> {
    let raw = fs::read_to_string(path)?;
    let threshold = raw.trim().parse::<u8>().map_err(|err| {
        AsusFanError::StateError(format!(
            "Invalid battery charge threshold in {}: {err}",
            path.display()
        ))
    })?;
    if threshold > MAX_BATTERY_CHARGE_LIMIT {
        return Err(AsusFanError::StateError(format!(
            "Battery charge threshold in {} exceeds 100%",
            path.display()
        )));
    }
    Ok(threshold)
}

fn status_from_paths(paths: &[PathBuf]) -> Result<BatteryChargeStatus, AsusFanError> {
    let mut values = paths.iter().map(|path| read_threshold(path));
    let first = match values.next() {
        Some(value) => Some(value?),
        None => None,
    };
    let mut uniform = first;
    for value in values {
        if Some(value?) != first {
            uniform = None;
        }
    }

    Ok(BatteryChargeStatus {
        supported_batteries: paths.len(),
        current_threshold: uniform,
        saved_threshold: None,
    })
}

/// Read thresholds from all power supplies exposing the standard sysfs attribute.
pub fn read_charge_status(power_supply_root: &Path) -> Result<BatteryChargeStatus, AsusFanError> {
    status_from_paths(&threshold_paths(power_supply_root)?)
}

/// Set and verify the charge stop threshold on all compatible power supplies.
pub fn apply_charge_limit(
    power_supply_root: &Path,
    threshold: u8,
) -> Result<BatteryChargeStatus, AsusFanError> {
    if !(MIN_BATTERY_CHARGE_LIMIT..=MAX_BATTERY_CHARGE_LIMIT).contains(&threshold) {
        return Err(AsusFanError::StateError(format!(
            "Battery charge limit must be between {MIN_BATTERY_CHARGE_LIMIT}% and {MAX_BATTERY_CHARGE_LIMIT}%"
        )));
    }

    let paths = threshold_paths(power_supply_root)?;
    if paths.is_empty() {
        return Err(AsusFanError::StateError(
            "No battery charge threshold is supported by this system".into(),
        ));
    }

    let value = format!("{threshold}\n");
    for path in &paths {
        fs::write(path, &value)?;
    }

    let status = status_from_paths(&paths)?;
    if status.current_threshold != Some(threshold) {
        return Err(AsusFanError::StateError(format!(
            "Battery firmware did not apply the requested {threshold}% charge limit"
        )));
    }
    Ok(status)
}
