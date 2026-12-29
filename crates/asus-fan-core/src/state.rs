//! Atomic JSON state storage with advisory `flock` locking for `asus-fan-ctl`.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::battery::{MAX_BATTERY_CHARGE_LIMIT, MIN_BATTERY_CHARGE_LIMIT};
use crate::curves::{
    validate_curve, ProfileCurves, ALL_CUSTOM_PROFILE_NAMES, BUILTIN_CUSTOM_PROFILES,
    EDITABLE_PROFILE_NAMES,
};
use crate::error::AsusFanError;
use crate::fs_util::{acquire_exclusive_lock, atomic_write_0644, parse_pwm_channel, FileLockGuard};
use crate::hwmon::sort_channel_names;
use crate::power_mode::USER_MODES;

pub const DEFAULT_STATE_DIR: &str = "/var/lib/asus-fan-ctl";

/// Persisted factory default fan curves and capture metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryDefault {
    pub version: u32,
    pub captured_at: String,
    pub temp_scale: i32,
    pub system_power_mode_at_capture: String,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(flatten)]
    pub curves: BTreeMap<String, Vec<(i32, i32)>>,
}

/// Persisted custom (`quiet`, `balanced`, `performance`, `user1`, `user2`) fan curve profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilesState {
    pub version: u32,
    pub generated_at: String,
    #[serde(default)]
    pub channels: Vec<String>,
    pub profiles: ProfileCurves,
}

/// Persisted active user mode configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigState {
    pub version: u32,
    pub mode: String,
    pub updated_at: String,
}

/// Exclusive advisory `flock` guard that releases the lock on drop.
pub struct StateLockGuard {
    _guard: FileLockGuard,
}

/// Manages factory backup, generated profiles, and active user mode JSON files.
#[derive(Debug, Clone)]
pub struct StateStore {
    state_dir: PathBuf,
}

fn extract_channel_keys<'a>(
    keys: impl Iterator<Item = &'a String>,
) -> Result<Vec<String>, AsusFanError> {
    let matched: Vec<String> = keys
        .filter(|k| parse_pwm_channel(k).is_some())
        .cloned()
        .collect();
    if matched.is_empty() {
        return Err(AsusFanError::InvalidCurve(
            "No pwm<N> curve channels found in state data".to_string(),
        ));
    }
    sort_channel_names(&matched)
}

fn parse_curve_value(value: &Value) -> Result<Vec<(i32, i32)>, AsusFanError> {
    let arr = value.as_array().ok_or_else(|| {
        AsusFanError::InvalidCurve("Curve value must be a JSON array of [temp, pwm] pairs".into())
    })?;
    let mut points = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = item.as_array().ok_or_else(|| {
            AsusFanError::InvalidCurve("Curve point must be a 2-element JSON array".into())
        })?;
        if pair.len() != 2 {
            return Err(AsusFanError::InvalidCurve(format!(
                "Curve point must have 2 elements, got {}",
                pair.len()
            )));
        }
        let temp = pair[0]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| {
                AsusFanError::InvalidCurve("Curve temperature must be an integer".into())
            })?;
        let pwm = pair[1]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| AsusFanError::InvalidCurve("Curve PWM must be an integer".into()))?;
        points.push((temp, pwm));
    }
    validate_curve(&points)
}

fn atomic_write_json(path: &Path, payload: &Value) -> Result<(), AsusFanError> {
    let mut serialized = serde_json::to_string_pretty(payload)
        .map_err(|exc| AsusFanError::StateError(format!("Failed to serialize JSON: {exc}")))?;
    serialized.push('\n');
    atomic_write_0644(path, serialized.as_bytes())?;
    Ok(())
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>, AsusFanError> {
    let raw = fs::read_to_string(path).map_err(|exc| {
        AsusFanError::StateError(format!(
            "Failed to read state file {}: {exc}",
            path.display()
        ))
    })?;
    let parsed: Value = serde_json::from_str(&raw).map_err(|exc| {
        AsusFanError::StateError(format!("Invalid JSON in {}: {exc}", path.display()))
    })?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err(AsusFanError::StateError(format!(
            "JSON root must be an object in {}",
            path.display()
        ))),
    }
}

impl StateStore {
    /// Create a new `StateStore` rooted at `state_dir`.
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            state_dir: state_dir.into(),
        }
    }

    pub fn factory_file(&self) -> PathBuf {
        self.state_dir.join("factory_default.json")
    }

    pub fn profiles_file(&self) -> PathBuf {
        self.state_dir.join("profiles.json")
    }

    pub fn config_file(&self) -> PathBuf {
        self.state_dir.join("config.json")
    }

    pub fn battery_charge_limit_file(&self) -> PathBuf {
        self.state_dir.join("battery_charge_limit")
    }

    pub fn load_battery_charge_limit(&self) -> Result<Option<u8>, AsusFanError> {
        let path = self.battery_charge_limit_file();
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let threshold = raw.trim().parse::<u8>().map_err(|err| {
            AsusFanError::StateError(format!(
                "Invalid battery charge limit in {}: {err}",
                path.display()
            ))
        })?;
        if !(MIN_BATTERY_CHARGE_LIMIT..=MAX_BATTERY_CHARGE_LIMIT).contains(&threshold) {
            return Err(AsusFanError::StateError(format!(
                "Battery charge limit in {} must be between {MIN_BATTERY_CHARGE_LIMIT}% and {MAX_BATTERY_CHARGE_LIMIT}%",
                path.display()
            )));
        }
        Ok(Some(threshold))
    }

    pub fn save_battery_charge_limit(&self, threshold: u8) -> Result<(), AsusFanError> {
        if !(MIN_BATTERY_CHARGE_LIMIT..=MAX_BATTERY_CHARGE_LIMIT).contains(&threshold) {
            return Err(AsusFanError::StateError(format!(
                "Battery charge limit must be between {MIN_BATTERY_CHARGE_LIMIT}% and {MAX_BATTERY_CHARGE_LIMIT}%"
            )));
        }
        atomic_write_0644(
            &self.battery_charge_limit_file(),
            format!("{threshold}\n").as_bytes(),
        )?;
        Ok(())
    }

    pub fn lock_file(&self) -> PathBuf {
        self.state_dir.join(".lock")
    }

    /// Acquire an exclusive advisory file lock (`flock`) for state mutations.
    pub fn locked(&self) -> Result<StateLockGuard, AsusFanError> {
        Ok(StateLockGuard {
            _guard: acquire_exclusive_lock(&self.lock_file())?,
        })
    }

    pub fn has_factory_default(&self) -> bool {
        self.factory_file().is_file()
    }

    pub fn is_initialized(&self) -> bool {
        self.factory_file().is_file()
            && self.profiles_file().is_file()
            && self.config_file().is_file()
    }

    /// Persist `factory_default.json` atomically and return the validated state.
    pub fn save_factory_default(
        &self,
        curves: &BTreeMap<String, Vec<(i32, i32)>>,
        temp_scale: i32,
        system_power_mode: &str,
    ) -> Result<FactoryDefault, AsusFanError> {
        if temp_scale != 1 && temp_scale != 1000 {
            return Err(AsusFanError::StateError(format!(
                "Invalid temp_scale: {temp_scale}"
            )));
        }
        let ch_keys = extract_channel_keys(curves.keys())?;

        let mut payload = Map::new();
        payload.insert("version".to_string(), Value::from(1));
        payload.insert(
            "captured_at".to_string(),
            Value::from(Utc::now().to_rfc3339()),
        );
        payload.insert("temp_scale".to_string(), Value::from(temp_scale));
        payload.insert(
            "system_power_mode_at_capture".to_string(),
            Value::from(system_power_mode),
        );
        payload.insert(
            "channels".to_string(),
            Value::Array(ch_keys.iter().cloned().map(Value::from).collect()),
        );

        for ch in &ch_keys {
            let validated = validate_curve(&curves[ch])?;
            let pts: Vec<Value> = validated
                .into_iter()
                .map(|(t, p)| Value::Array(vec![Value::from(t), Value::from(p)]))
                .collect();
            payload.insert(ch.clone(), Value::Array(pts));
        }

        atomic_write_json(&self.factory_file(), &Value::Object(payload))?;
        self.load_factory_default()
    }

    /// Load and validate `factory_default.json` (including legacy `v2` files lacking `"channels"`).
    pub fn load_factory_default(&self) -> Result<FactoryDefault, AsusFanError> {
        let data = read_json_object(&self.factory_file())?;
        let ch_keys = extract_channel_keys(data.keys())?;

        let mut curves = BTreeMap::new();
        for ch in &ch_keys {
            curves.insert(ch.clone(), parse_curve_value(&data[ch])?);
        }

        let version = data
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);
        let captured_at = data
            .get("captured_at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let temp_scale = data
            .get("temp_scale")
            .and_then(|v| v.as_i64())
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(1000);
        let system_power_mode_at_capture = data
            .get("system_power_mode_at_capture")
            .and_then(|v| v.as_str())
            .unwrap_or("balanced")
            .to_string();

        Ok(FactoryDefault {
            version,
            captured_at,
            temp_scale,
            system_power_mode_at_capture,
            channels: ch_keys,
            curves,
        })
    }

    /// Persist `profiles.json` atomically and return the validated profiles state.
    pub fn save_profiles(&self, profiles: &ProfileCurves) -> Result<ProfilesState, AsusFanError> {
        let mut serialized_profiles: ProfileCurves = BTreeMap::new();
        let mut expected_channels: Option<Vec<String>> = None;

        for name in ALL_CUSTOM_PROFILE_NAMES {
            let Some(ch_map) = profiles.get(name) else {
                return Err(AsusFanError::InvalidCurve(format!(
                    "Missing profile '{name}'"
                )));
            };
            let ch_keys = extract_channel_keys(ch_map.keys())?;
            if let Some(ref expected) = expected_channels {
                if &ch_keys != expected {
                    return Err(AsusFanError::InvalidCurve(format!(
                        "Channel mismatch in profile '{name}': {ch_keys:?} != {expected:?}"
                    )));
                }
            } else {
                expected_channels = Some(ch_keys.clone());
            }

            let mut validated_channels = BTreeMap::new();
            for ch in &ch_keys {
                validated_channels.insert(ch.clone(), validate_curve(&ch_map[ch])?);
            }
            serialized_profiles.insert(name.to_string(), validated_channels);
        }

        let state = ProfilesState {
            version: 1,
            generated_at: Utc::now().to_rfc3339(),
            channels: expected_channels.unwrap_or_default(),
            profiles: serialized_profiles,
        };
        let payload = serde_json::to_value(&state).map_err(|exc| {
            AsusFanError::StateError(format!("Failed to serialize profiles: {exc}"))
        })?;
        atomic_write_json(&self.profiles_file(), &payload)?;
        self.load_profiles()
    }

    /// Load and validate `profiles.json`.
    /// For backward compatibility with legacy v0.2/v0.3.0 files lacking `user1`/`user2`,
    /// missing editable slots are synthesized in memory from `balanced` and `performance`.
    pub fn load_profiles(&self) -> Result<ProfilesState, AsusFanError> {
        let data = read_json_object(&self.profiles_file())?;
        let profiles_obj = data
            .get("profiles")
            .and_then(|v| v.as_object())
            .ok_or_else(|| AsusFanError::InvalidCurve("Invalid profiles.json structure".into()))?;

        let mut validated = BTreeMap::new();
        let mut expected_channels: Option<Vec<String>> = None;

        for name in BUILTIN_CUSTOM_PROFILES {
            let profile_map = profiles_obj
                .get(name)
                .and_then(|v| v.as_object())
                .ok_or_else(|| {
                    AsusFanError::InvalidCurve(format!(
                        "Profile '{name}' missing from profiles.json"
                    ))
                })?;
            let ch_keys = extract_channel_keys(profile_map.keys())?;
            if let Some(ref expected) = expected_channels {
                if &ch_keys != expected {
                    return Err(AsusFanError::InvalidCurve(format!(
                        "Channel mismatch in profile '{name}': {ch_keys:?} != {expected:?}"
                    )));
                }
            } else {
                expected_channels = Some(ch_keys.clone());
            }

            let mut validated_channels = BTreeMap::new();
            for ch in &ch_keys {
                validated_channels.insert(ch.clone(), parse_curve_value(&profile_map[ch])?);
            }
            validated.insert(name.to_string(), validated_channels);
        }

        let expected = expected_channels.as_deref().unwrap_or(&[]);
        for name in EDITABLE_PROFILE_NAMES {
            if let Some(val) = profiles_obj.get(name) {
                let profile_map = val.as_object().ok_or_else(|| {
                    AsusFanError::InvalidCurve(format!(
                        "Profile '{name}' in profiles.json must be an object"
                    ))
                })?;
                let ch_keys = extract_channel_keys(profile_map.keys())?;
                if ch_keys != expected {
                    return Err(AsusFanError::InvalidCurve(format!(
                        "Channel mismatch in profile '{name}': {ch_keys:?} != {expected:?}"
                    )));
                }
                let mut validated_channels = BTreeMap::new();
                for ch in &ch_keys {
                    validated_channels.insert(ch.clone(), parse_curve_value(&profile_map[ch])?);
                }
                validated.insert(name.to_string(), validated_channels);
            } else {
                let seed = if name == "user1" {
                    "balanced"
                } else {
                    "performance"
                };
                validated.insert(name.to_string(), validated[seed].clone());
            }
        }

        let version = data
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);
        let generated_at = data
            .get("generated_at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        Ok(ProfilesState {
            version,
            generated_at,
            channels: expected_channels.unwrap_or_default(),
            profiles: validated,
        })
    }

    /// Persist `config.json` atomically with the given user mode.
    pub fn save_config(&self, mode: &str) -> Result<ConfigState, AsusFanError> {
        if !USER_MODES.contains(&mode) {
            return Err(AsusFanError::InvalidMode(format!("Invalid mode: {mode:?}")));
        }
        let state = ConfigState {
            version: 1,
            mode: mode.to_string(),
            updated_at: Utc::now().to_rfc3339(),
        };
        let payload = serde_json::to_value(&state).map_err(|exc| {
            AsusFanError::StateError(format!("Failed to serialize config: {exc}"))
        })?;
        atomic_write_json(&self.config_file(), &payload)?;
        Ok(state)
    }

    /// Load and validate `config.json`.
    pub fn load_config(&self) -> Result<ConfigState, AsusFanError> {
        let data = read_json_object(&self.config_file())?;
        let mode = data.get("mode").and_then(|v| v.as_str()).ok_or_else(|| {
            AsusFanError::InvalidMode("Invalid mode in config.json: missing".into())
        })?;
        if !USER_MODES.contains(&mode) {
            return Err(AsusFanError::InvalidMode(format!(
                "Invalid mode in config.json: {mode:?}"
            )));
        }

        let version = data
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);
        let updated_at = data
            .get("updated_at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        Ok(ConfigState {
            version,
            mode: mode.to_string(),
            updated_at,
        })
    }

    /// Remove `config.json` and `profiles.json` while NEVER removing `factory_default.json`.
    pub fn clear_active_state(&self) -> Result<(), AsusFanError> {
        for target in [self.config_file(), self.profiles_file()] {
            if let Err(err) = fs::remove_file(target) {
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(AsusFanError::Io(err));
                }
            }
        }
        Ok(())
    }
}
