//! Controller orchestrating setup, mode switching, sync, status, and reset.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::battery::{apply_charge_limit, read_charge_status, BatteryChargeStatus};
use crate::curves::{
    generate_custom_profiles, pwm_to_pct, validate_curve, validate_curve_above_factory,
    ChannelCurves, ProfileCurves, ALL_CUSTOM_PROFILE_NAMES, EDITABLE_PROFILE_NAMES,
};
use crate::error::AsusFanError;
use crate::event_log::{EventLog, LogLevel};
use crate::hwmon::{
    discover_hwmon, fan_rpm_from_sensors, read_channel_curve, read_enable, read_fan_sensors,
    reset_channel_to_factory_buffer, sort_channel_names, write_channel_curve, FanSensor,
    HwmonDevice,
};
use crate::power_mode::{read_system_power_mode, resolve_target_profile, USER_MODES};
use crate::sensors::{read_temperatures, Temperatures};
use crate::state::StateStore;
use crate::APP_VERSION;

pub type HwmonDiscoverer = Arc<dyn Fn() -> Result<HwmonDevice, AsusFanError> + Send + Sync>;
pub type PowerModeReader = Arc<dyn Fn() -> (String, String) + Send + Sync>;
pub type TempReader = Arc<dyn Fn() -> Temperatures + Send + Sync>;

/// Single fan curve point formatted for JSON status output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePointJson {
    pub temp_c: i32,
    pub pwm: i32,
    pub pct: i32,
}

/// JSON payload returned by mutating controller actions (`setup`, `set-mode`, `sync`, `reset`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPayload {
    pub ok: bool,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_power_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hwmon_path: Option<String>,
    pub dry_run: bool,
}

/// Live device, power mode, sensor, and profile status payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusPayload {
    pub version: String,
    pub initialized: bool,
    pub has_factory_default: bool,
    pub hwmon_path: Option<String>,
    pub rpm_hwmon_path: Option<String>,
    pub temp_scale: Option<i32>,
    pub channels: Vec<String>,
    pub fan_rpm: BTreeMap<String, Option<i32>>,
    pub fans: Vec<FanSensor>,
    pub enable_states: BTreeMap<String, i32>,
    pub temperatures: Temperatures,
    pub user_mode: Option<String>,
    pub system_power_mode: String,
    pub system_power_mode_source: String,
    pub effective_profile: Option<String>,
    pub pwm1_enable: Option<i32>,
    pub pwm2_enable: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hwmon_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curves: Option<BTreeMap<String, BTreeMap<String, Vec<CurvePointJson>>>>,
}

/// Coordinates hwmon I/O, curve generation, power-mode resolution, and state persistence.
#[derive(Clone)]
pub struct FanController {
    state_store: StateStore,
    hwmon_discoverer: HwmonDiscoverer,
    power_mode_reader: PowerModeReader,
    temp_reader: TempReader,
    event_log: EventLog,
    log_source: String,
    power_supply_root: PathBuf,
    dry_run: bool,
}

fn default_hwmon_discoverer() -> Result<HwmonDevice, AsusFanError> {
    let env: HashMap<String, String> = std::env::vars().collect();
    discover_hwmon(Path::new("/sys/class/hwmon"), &env)
}

fn default_power_mode_reader() -> (String, String) {
    let env: HashMap<String, String> = std::env::vars().collect();
    read_system_power_mode(&env, None)
}

fn default_temp_reader() -> Temperatures {
    let env: HashMap<String, String> = std::env::vars().collect();
    read_temperatures(None, None, &env)
}

fn format_curve_map(
    curve_map: &BTreeMap<String, Vec<(i32, i32)>>,
    curve_channels: &[String],
) -> BTreeMap<String, Vec<CurvePointJson>> {
    let mut formatted = BTreeMap::new();
    for ch in curve_channels {
        if let Some(points) = curve_map.get(ch) {
            let pts: Vec<CurvePointJson> = points
                .iter()
                .filter_map(|&(temp_c, pwm)| {
                    pwm_to_pct(pwm)
                        .ok()
                        .map(|pct| CurvePointJson { temp_c, pwm, pct })
                })
                .collect();
            formatted.insert(ch.clone(), pts);
        }
    }
    formatted
}

impl FanController {
    /// Create a new `FanController` using default sysfs readers.
    pub fn new(state_store: StateStore, dry_run: bool) -> Self {
        let state_dir = state_store
            .factory_file()
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let event_log = EventLog::new(state_dir);
        Self {
            state_store,
            hwmon_discoverer: Arc::new(default_hwmon_discoverer),
            power_mode_reader: Arc::new(default_power_mode_reader),
            temp_reader: Arc::new(default_temp_reader),
            event_log,
            log_source: "cli".to_string(),
            power_supply_root: PathBuf::from("/sys/class/power_supply"),
            dry_run,
        }
    }

    pub fn with_log_source(mut self, source: impl Into<String>) -> Self {
        self.log_source = source.into();
        self
    }

    pub fn with_power_supply_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.power_supply_root = root.into();
        self
    }

    pub fn event_log(&self) -> &EventLog {
        &self.event_log
    }

    pub(crate) fn log_event_as(
        &self,
        level: LogLevel,
        source: &str,
        action: &str,
        message: impl Into<String>,
    ) {
        if !self.dry_run {
            self.event_log.append(level, source, action, message);
        }
    }

    fn log_event(&self, level: LogLevel, action: &str, message: impl Into<String>) {
        self.log_event_as(level, &self.log_source, action, message);
    }

    pub fn with_hwmon_discoverer(mut self, discoverer: HwmonDiscoverer) -> Self {
        self.hwmon_discoverer = discoverer;
        self
    }

    pub fn with_power_mode_reader(mut self, reader: PowerModeReader) -> Self {
        self.power_mode_reader = reader;
        self
    }

    pub fn with_temp_reader(mut self, reader: TempReader) -> Self {
        self.temp_reader = reader;
        self
    }

    pub fn state_store(&self) -> &StateStore {
        &self.state_store
    }

    pub fn discover_hwmon(&self) -> Result<HwmonDevice, AsusFanError> {
        (self.hwmon_discoverer)()
    }

    pub fn read_power_mode(&self) -> (String, String) {
        (self.power_mode_reader)()
    }

    fn apply_profile_to_device(
        &self,
        device: &HwmonDevice,
        target_profile: &str,
        factory_curves: &BTreeMap<String, Vec<(i32, i32)>>,
        profiles_map: Option<&ProfileCurves>,
    ) -> Result<(), AsusFanError> {
        let loaded_profiles;
        let (curves, enable_val) = if target_profile == "factory" {
            (factory_curves, 2)
        } else {
            let map = match profiles_map {
                Some(m) => m,
                None => {
                    loaded_profiles = self.state_store.load_profiles()?;
                    &loaded_profiles.profiles
                }
            };
            let selected = map.get(target_profile).ok_or_else(|| {
                AsusFanError::InvalidMode(format!(
                    "Profile {target_profile:?} missing from profiles.json"
                ))
            })?;
            (selected, 1)
        };

        for ch in &device.channels {
            let pts = curves.get(ch).ok_or_else(|| {
                AsusFanError::InvalidCurve(format!(
                    "Missing curve data for channel {ch:?} in profile {target_profile:?}"
                ))
            })?;
            write_channel_curve(device, ch, pts, enable_val, self.dry_run)?;
        }
        Ok(())
    }

    /// Capture factory curves (if absent), generate custom curves, and activate factory.
    pub fn setup(&self) -> Result<ActionPayload, AsusFanError> {
        let result = self.setup_inner();
        match &result {
            Ok((payload, ch_count)) => self.log_event(
                LogLevel::Info,
                "setup",
                format!(
                    "Initialized fan profiles (hwmon={}, channels={ch_count})",
                    payload.hwmon_path.as_deref().unwrap_or("unknown")
                ),
            ),
            Err(err) => self.log_event(LogLevel::Error, "setup", err.to_string()),
        }
        result.map(|(payload, _)| payload)
    }

    fn setup_inner(&self) -> Result<(ActionPayload, usize), AsusFanError> {
        let _guard = self.state_store.locked()?;
        if self.state_store.is_initialized() {
            return Err(AsusFanError::AlreadyInitialized(
                "Fan profiles are already initialized. Run 'reset' first to set up again."
                    .to_string(),
            ));
        }

        let device = (self.hwmon_discoverer)()?;
        let (sys_mode, _) = (self.power_mode_reader)();

        let factory_curves = if !self.state_store.has_factory_default() {
            for ch in &device.channels {
                if read_enable(&device, ch)? == 1 {
                    reset_channel_to_factory_buffer(&device, ch, self.dry_run)?;
                }
            }
            let mut captured = BTreeMap::new();
            for ch in &device.channels {
                let raw = read_channel_curve(&device, ch)?;
                captured.insert(ch.clone(), validate_curve(&raw)?);
            }
            if self.dry_run {
                captured
            } else {
                self.state_store
                    .save_factory_default(&captured, device.temp_scale, &sys_mode)?
                    .curves
            }
        } else {
            self.state_store.load_factory_default()?.curves
        };

        let custom_profiles = generate_custom_profiles(&factory_curves)?;
        self.apply_profile_to_device(&device, "factory", &factory_curves, Some(&custom_profiles))?;

        if !self.dry_run {
            self.state_store.save_profiles(&custom_profiles)?;
            self.state_store.save_config("factory")?;
        }

        Ok((
            ActionPayload {
                ok: true,
                action: "setup".to_string(),
                status: None,
                mode: Some("factory".to_string()),
                system_power_mode: Some(sys_mode),
                effective_profile: Some("factory".to_string()),
                hwmon_path: Some(device.curve_dir.display().to_string()),
                dry_run: self.dry_run,
            },
            device.channels.len(),
        ))
    }

    /// Persist user mode and immediately apply the resolved profile to hwmon.
    /// Writes hwmon strictly before saving `config.json`.
    pub fn set_mode(&self, mode: &str) -> Result<ActionPayload, AsusFanError> {
        let result = self.set_mode_inner(mode);
        match &result {
            Ok(payload) => self.log_event(
                LogLevel::Info,
                "set-mode",
                format!(
                    "mode={mode}, effective={}, power_mode={}",
                    payload.effective_profile.as_deref().unwrap_or("unknown"),
                    payload.system_power_mode.as_deref().unwrap_or("unknown")
                ),
            ),
            Err(err) => self.log_event(LogLevel::Error, "set-mode", err.to_string()),
        }
        result
    }

    fn set_mode_inner(&self, mode: &str) -> Result<ActionPayload, AsusFanError> {
        if !USER_MODES.contains(&mode) {
            return Err(AsusFanError::InvalidMode(format!(
                "Invalid mode: {mode:?}. Choose one of {USER_MODES:?}"
            )));
        }

        let _guard = self.state_store.locked()?;
        if !self.state_store.is_initialized() {
            return Err(AsusFanError::NotInitialized(
                "Application is not initialized yet. Run 'setup' first.".to_string(),
            ));
        }

        let device = (self.hwmon_discoverer)()?;
        let (sys_mode, _) = (self.power_mode_reader)();
        let target = resolve_target_profile(mode, &sys_mode)?;
        let factory = self.state_store.load_factory_default()?;
        let profiles = self.state_store.load_profiles()?;

        // Write hardware BEFORE saving config so hwmon failures never corrupt saved mode.
        self.apply_profile_to_device(&device, &target, &factory.curves, Some(&profiles.profiles))?;

        if !self.dry_run {
            self.state_store.save_config(mode)?;
        }

        Ok(ActionPayload {
            ok: true,
            action: "set-mode".to_string(),
            status: None,
            mode: Some(mode.to_string()),
            system_power_mode: Some(sys_mode),
            effective_profile: Some(target),
            hwmon_path: Some(device.curve_dir.display().to_string()),
            dry_run: self.dry_run,
        })
    }

    /// Validate and save a custom profile (`user1` or `user2`).
    /// When the edited profile is currently active, writes hwmon strictly before saving
    /// `profiles.json`.
    pub fn save_custom_profile(
        &self,
        profile_name: &str,
        curves: &ChannelCurves,
    ) -> Result<ActionPayload, AsusFanError> {
        let result = self.save_custom_profile_inner(profile_name, curves);
        match &result {
            Ok((_, ch_count, applied_live)) => self.log_event(
                LogLevel::Info,
                "save-profile",
                format!(
                    "Saved custom profile '{profile_name}' \
                     (channels={ch_count}, applied_live={applied_live})"
                ),
            ),
            Err(err) => self.log_event(LogLevel::Error, "save-profile", err.to_string()),
        }
        result.map(|(payload, _, _)| payload)
    }

    fn save_custom_profile_inner(
        &self,
        profile_name: &str,
        curves: &ChannelCurves,
    ) -> Result<(ActionPayload, usize, bool), AsusFanError> {
        if !EDITABLE_PROFILE_NAMES.contains(&profile_name) {
            return Err(AsusFanError::InvalidMode(format!(
                "Profile {profile_name:?} is not editable. Choose one of {EDITABLE_PROFILE_NAMES:?}"
            )));
        }

        let _guard = self.state_store.locked()?;
        if !self.state_store.is_initialized() {
            return Err(AsusFanError::NotInitialized(
                "Application is not initialized yet. Run 'setup' first.".to_string(),
            ));
        }

        let factory = self.state_store.load_factory_default()?;
        let profiles = self.state_store.load_profiles()?;
        let cfg = self.state_store.load_config()?;

        let expected_channels = if !factory.channels.is_empty() {
            factory.channels.clone()
        } else {
            let keys: Vec<String> = factory.curves.keys().cloned().collect();
            sort_channel_names(&keys)?
        };
        let submitted_keys: Vec<String> = curves.keys().cloned().collect();
        let submitted_channels = sort_channel_names(&submitted_keys)?;
        if submitted_channels != expected_channels {
            return Err(AsusFanError::InvalidCurve(format!(
                "Channel mismatch for profile '{profile_name}': \
                 {submitted_channels:?} != {expected_channels:?}"
            )));
        }

        let mut validated_channels = BTreeMap::new();
        for ch in &expected_channels {
            let factory_curve = factory.curves.get(ch).ok_or_else(|| {
                AsusFanError::InvalidCurve(format!("Missing factory curve for channel {ch:?}"))
            })?;
            let validated = validate_curve_above_factory(&curves[ch], factory_curve)?;
            validated_channels.insert(ch.clone(), validated);
        }

        let mut updated_profiles = profiles.profiles.clone();
        updated_profiles.insert(profile_name.to_string(), validated_channels);

        let applied_live = cfg.mode == profile_name;
        let hwmon_path = if applied_live {
            let device = (self.hwmon_discoverer)()?;
            // Write hardware BEFORE saving profiles.json so hwmon failures leave state intact.
            self.apply_profile_to_device(
                &device,
                profile_name,
                &factory.curves,
                Some(&updated_profiles),
            )?;
            Some(device.curve_dir.display().to_string())
        } else {
            None
        };

        if !self.dry_run {
            self.state_store.save_profiles(&updated_profiles)?;
        }

        let status = if applied_live {
            "saved_and_applied"
        } else {
            "saved"
        };
        Ok((
            ActionPayload {
                ok: true,
                action: "save-profile".to_string(),
                status: Some(status.to_string()),
                mode: Some(cfg.mode),
                system_power_mode: None,
                effective_profile: Some(profile_name.to_string()),
                hwmon_path,
                dry_run: self.dry_run,
            },
            expected_channels.len(),
            applied_live,
        ))
    }

    /// Read live battery threshold support and the saved user-selected limit.
    pub fn battery_charge_status(&self) -> Result<BatteryChargeStatus, AsusFanError> {
        let mut status = read_charge_status(&self.power_supply_root)?;
        status.saved_threshold = self.state_store.load_battery_charge_limit()?;
        Ok(status)
    }

    /// Apply and persist a battery charge threshold after sysfs verifies the write.
    pub fn set_battery_charge_limit(
        &self,
        threshold: u8,
    ) -> Result<BatteryChargeStatus, AsusFanError> {
        if self.dry_run {
            return Err(AsusFanError::StateError(
                "Battery charge limits cannot be changed in dry-run mode".into(),
            ));
        }

        let _guard = self.state_store.locked()?;
        let mut status = apply_charge_limit(&self.power_supply_root, threshold)?;
        self.state_store.save_battery_charge_limit(threshold)?;
        status.saved_threshold = Some(threshold);
        Ok(status)
    }

    fn restore_saved_battery_charge_limit(&self) {
        if self.dry_run || !matches!(self.log_source.as_str(), "boot" | "wake") {
            return;
        }

        let threshold = match self.state_store.load_battery_charge_limit() {
            Ok(Some(threshold)) => threshold,
            Ok(None) => return,
            Err(err) => {
                self.log_event(
                    LogLevel::Warn,
                    "battery-charge-limit",
                    format!("Could not load saved battery charge limit: {err}"),
                );
                return;
            }
        };

        match apply_charge_limit(&self.power_supply_root, threshold) {
            Ok(_) => self.log_event(
                LogLevel::Info,
                "battery-charge-limit",
                format!("Restored battery charge limit to {threshold}%"),
            ),
            Err(err) => self.log_event(
                LogLevel::Warn,
                "battery-charge-limit",
                format!("Could not restore battery charge limit: {err}"),
            ),
        }
    }

    /// Re-detect hwmon and reapply the profile resolved from saved config and power mode.
    pub fn sync(&self) -> Result<ActionPayload, AsusFanError> {
        self.sync_with_error_logging(true)
    }

    pub(crate) fn sync_with_error_logging(
        &self,
        log_errors: bool,
    ) -> Result<ActionPayload, AsusFanError> {
        let result = self.sync_inner();
        match &result {
            Ok(payload) if payload.status.as_deref() == Some("applied") => self.log_event(
                LogLevel::Info,
                "sync",
                format!(
                    "source={}, mode={}, effective={}",
                    self.log_source,
                    payload.mode.as_deref().unwrap_or("unknown"),
                    payload.effective_profile.as_deref().unwrap_or("unknown")
                ),
            ),
            Ok(_) => {}
            Err(err) if log_errors => self.log_event(LogLevel::Error, "sync", err.to_string()),
            Err(_) => {}
        }
        result
    }

    fn sync_inner(&self) -> Result<ActionPayload, AsusFanError> {
        let _guard = self.state_store.locked()?;
        self.restore_saved_battery_charge_limit();
        if !self.state_store.is_initialized() {
            return Ok(ActionPayload {
                ok: true,
                action: "sync".to_string(),
                status: Some("skipped_uninitialized".to_string()),
                mode: None,
                system_power_mode: None,
                effective_profile: None,
                hwmon_path: None,
                dry_run: self.dry_run,
            });
        }

        let device = (self.hwmon_discoverer)()?;
        let cfg = self.state_store.load_config()?;
        let (sys_mode, _) = (self.power_mode_reader)();
        let target = resolve_target_profile(&cfg.mode, &sys_mode)?;
        let factory = self.state_store.load_factory_default()?;
        let profiles = self.state_store.load_profiles()?;

        self.apply_profile_to_device(&device, &target, &factory.curves, Some(&profiles.profiles))?;

        Ok(ActionPayload {
            ok: true,
            action: "sync".to_string(),
            status: Some("applied".to_string()),
            mode: Some(cfg.mode),
            system_power_mode: Some(sys_mode),
            effective_profile: Some(target),
            hwmon_path: Some(device.curve_dir.display().to_string()),
            dry_run: self.dry_run,
        })
    }

    /// Return live device, power mode, sensor, and profile status (safe if hwmon is missing).
    /// Intentionally avoids acquiring the write lock so unprivileged readers can query status.
    pub fn status(&self, with_curves: bool) -> StatusPayload {
        let (sys_mode, sys_source) = (self.power_mode_reader)();
        let initialized = self.state_store.is_initialized();
        let has_factory_default = self.state_store.has_factory_default();

        let mut hwmon_path = None;
        let mut rpm_hwmon_path = None;
        let mut temp_scale = None;
        let mut channels = Vec::new();
        let mut fan_rpm = BTreeMap::from([("cpu".to_string(), None), ("gpu".to_string(), None)]);
        let mut fans = Vec::new();
        let mut enable_states = BTreeMap::new();
        let mut pwm1_enable = None;
        let mut pwm2_enable = None;
        let mut hwmon_error = None;

        match (self.hwmon_discoverer)() {
            Ok(device) => {
                hwmon_path = Some(device.curve_dir.display().to_string());
                rpm_hwmon_path = device.rpm_dir.as_ref().map(|p| p.display().to_string());
                temp_scale = Some(device.temp_scale);
                channels = device.channels.clone();
                fans = read_fan_sensors(&device);
                fan_rpm = fan_rpm_from_sensors(&fans);
                for ch in &device.channels {
                    if let Ok(val) = read_enable(&device, ch) {
                        enable_states.insert(ch.clone(), val);
                    }
                }
                pwm1_enable = enable_states.get("pwm1").copied();
                pwm2_enable = enable_states.get("pwm2").copied();
            }
            Err(exc) => {
                hwmon_error = Some(exc.to_string());
            }
        }

        let mut user_mode = None;
        let mut effective_profile = None;
        let mut curves = None;

        if initialized {
            if let Ok(cfg) = self.state_store.load_config() {
                effective_profile = resolve_target_profile(&cfg.mode, &sys_mode).ok();
                user_mode = Some(cfg.mode);
            }

            if with_curves {
                if let (Ok(factory_data), Ok(profiles_data)) = (
                    self.state_store.load_factory_default(),
                    self.state_store.load_profiles(),
                ) {
                    let curve_channels: Vec<String> = if !channels.is_empty() {
                        channels.clone()
                    } else if !factory_data.channels.is_empty() {
                        factory_data.channels.clone()
                    } else {
                        vec!["pwm1".to_string(), "pwm2".to_string()]
                    };

                    let mut curves_payload = BTreeMap::new();
                    curves_payload.insert(
                        "factory".to_string(),
                        format_curve_map(&factory_data.curves, &curve_channels),
                    );
                    for name in ALL_CUSTOM_PROFILE_NAMES {
                        if let Some(profile_map) = profiles_data.profiles.get(name) {
                            curves_payload.insert(
                                name.to_string(),
                                format_curve_map(profile_map, &curve_channels),
                            );
                        }
                    }
                    curves = Some(curves_payload);
                }
            }
        }

        StatusPayload {
            version: APP_VERSION.to_string(),
            initialized,
            has_factory_default,
            hwmon_path,
            rpm_hwmon_path,
            temp_scale,
            channels,
            fan_rpm,
            fans,
            enable_states,
            temperatures: (self.temp_reader)(),
            user_mode,
            system_power_mode: sys_mode,
            system_power_mode_source: sys_source,
            effective_profile,
            pwm1_enable,
            pwm2_enable,
            hwmon_error,
            curves,
        }
    }

    /// Restore factory curves (`enable=2`) and clear active config/profiles while preserving
    /// `factory_default.json`.
    pub fn reset(&self) -> Result<ActionPayload, AsusFanError> {
        let result = self.reset_inner();
        match &result {
            Ok(payload) => self.log_event(
                LogLevel::Info,
                "reset",
                format!(
                    "Restored factory default (hwmon={})",
                    payload.hwmon_path.as_deref().unwrap_or("unknown")
                ),
            ),
            Err(err) => self.log_event(LogLevel::Error, "reset", err.to_string()),
        }
        result
    }

    fn reset_inner(&self) -> Result<ActionPayload, AsusFanError> {
        let _guard = self.state_store.locked()?;
        if !self.state_store.is_initialized() {
            return Err(AsusFanError::NotInitialized(
                "Application is not initialized yet; no custom profiles to reset.".to_string(),
            ));
        }

        let device = (self.hwmon_discoverer)()?;
        let factory = self.state_store.load_factory_default()?;
        self.apply_profile_to_device(&device, "factory", &factory.curves, None)?;

        if !self.dry_run {
            self.state_store.clear_active_state()?;
        }

        Ok(ActionPayload {
            ok: true,
            action: "reset".to_string(),
            status: None,
            mode: None,
            system_power_mode: None,
            effective_profile: None,
            hwmon_path: Some(device.curve_dir.display().to_string()),
            dry_run: self.dry_run,
        })
    }
}
