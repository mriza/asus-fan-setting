//! Fan curve profiles, percentage-PWM conversion, interpolation, auto-lift, and validation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::AsusFanError;
use crate::hwmon::{sort_channel_names, POINT_COUNT};

pub const PROFILE_NAMES: [&str; 6] = [
    "factory",
    "quiet",
    "balanced",
    "performance",
    "user1",
    "user2",
];
pub const BUILTIN_CUSTOM_PROFILES: [&str; 3] = ["quiet", "balanced", "performance"];
pub const EDITABLE_PROFILE_NAMES: [&str; 2] = ["user1", "user2"];
pub const ALL_CUSTOM_PROFILE_NAMES: [&str; 5] =
    ["quiet", "balanced", "performance", "user1", "user2"];

pub const EXPORT_FORMAT_ID: &str = "asus-fan-setting-profile";
pub const EXPORT_FORMAT_VERSION: u32 = 1;
pub const MAX_IMPORT_FILE_BYTES: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedProfile {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub channels: Vec<String>,
    pub curves: ChannelCurves,
}

pub type ChannelCurves = BTreeMap<String, Vec<(i32, i32)>>;
pub type ProfileCurves = BTreeMap<String, ChannelCurves>;

type PctCurve = [(i32, i32); POINT_COUNT];

const QUIET_PWM1: PctCurve = [
    (30, 0),
    (45, 12),
    (55, 22),
    (62, 32),
    (70, 45),
    (78, 60),
    (85, 75),
    (92, 90),
];

const QUIET_PWM2: PctCurve = [
    (30, 0),
    (45, 12),
    (55, 22),
    (62, 34),
    (70, 48),
    (78, 62),
    (85, 78),
    (92, 90),
];

const QUIET_PWM3: PctCurve = [
    (30, 0),
    (45, 10),
    (55, 20),
    (62, 30),
    (70, 42),
    (78, 56),
    (85, 72),
    (92, 88),
];

const BALANCED_PWM1: PctCurve = [
    (30, 20),
    (45, 28),
    (52, 38),
    (58, 50),
    (64, 65),
    (70, 78),
    (78, 90),
    (85, 100),
];

const BALANCED_PWM2: PctCurve = [
    (30, 20),
    (45, 28),
    (52, 38),
    (58, 52),
    (64, 68),
    (70, 80),
    (78, 92),
    (85, 100),
];

const BALANCED_PWM3: PctCurve = [
    (30, 18),
    (45, 26),
    (52, 36),
    (58, 48),
    (64, 62),
    (70, 76),
    (78, 88),
    (85, 100),
];

const PERFORMANCE_PWM1: PctCurve = [
    (30, 30),
    (45, 42),
    (52, 55),
    (58, 68),
    (65, 80),
    (72, 90),
    (78, 96),
    (82, 100),
];

const PERFORMANCE_PWM2: PctCurve = [
    (30, 30),
    (45, 42),
    (52, 58),
    (58, 70),
    (65, 82),
    (72, 92),
    (78, 98),
    (82, 100),
];

const PERFORMANCE_PWM3: PctCurve = [
    (30, 28),
    (45, 40),
    (52, 54),
    (58, 66),
    (65, 78),
    (72, 88),
    (78, 95),
    (82, 100),
];

/// Return the base percentage curve for a custom profile and `pwm<N>` channel.
/// Channels beyond `pwm3` (e.g. `pwm4`) reuse the `pwm3` baseline.
pub fn base_curve_for_channel(
    profile: &str,
    channel: &str,
) -> Result<&'static PctCurve, AsusFanError> {
    match profile {
        "quiet" => Ok(match channel {
            "pwm1" => &QUIET_PWM1,
            "pwm2" => &QUIET_PWM2,
            _ => &QUIET_PWM3,
        }),
        "balanced" => Ok(match channel {
            "pwm1" => &BALANCED_PWM1,
            "pwm2" => &BALANCED_PWM2,
            _ => &BALANCED_PWM3,
        }),
        "performance" => Ok(match channel {
            "pwm1" => &PERFORMANCE_PWM1,
            "pwm2" => &PERFORMANCE_PWM2,
            _ => &PERFORMANCE_PWM3,
        }),
        _ => Err(AsusFanError::InvalidMode(format!(
            "Unknown custom curve profile: {profile:?}"
        ))),
    }
}

/// Convert an integer fan speed percentage (`0..=100`) to PWM (`0..=255`).
pub fn pct_to_pwm(pct: i32) -> Result<i32, AsusFanError> {
    if !(0..=100).contains(&pct) {
        return Err(AsusFanError::InvalidCurve(format!(
            "Invalid fan speed percentage: {pct} (must be 0..=100)"
        )));
    }
    Ok((pct * 255 + 50) / 100)
}

/// Convert an integer PWM value (`0..=255`) to rounded percentage (`0..=100`).
pub fn pwm_to_pct(pwm: i32) -> Result<i32, AsusFanError> {
    if !(0..=255).contains(&pwm) {
        return Err(AsusFanError::InvalidCurve(format!(
            "Invalid PWM value: {pwm} (must be 0..=255)"
        )));
    }
    Ok((pwm * 100 + 127) / 255)
}

/// Validate an 8-point monotonic curve `[(temp_c, pwm), ...]` within hardware bounds.
pub fn validate_curve(points: &[(i32, i32)]) -> Result<Vec<(i32, i32)>, AsusFanError> {
    if points.len() != POINT_COUNT {
        return Err(AsusFanError::InvalidCurve(format!(
            "Curve must contain exactly {POINT_COUNT} points, got {}",
            points.len()
        )));
    }

    let mut normalized = Vec::with_capacity(POINT_COUNT);
    let mut prev_t = -1;
    let mut prev_p = -1;
    for (idx, &(t, p)) in points.iter().enumerate() {
        if !(0..=105).contains(&t) {
            return Err(AsusFanError::InvalidCurve(format!(
                "Invalid temperature at point #{}: {t} (0..=105)",
                idx + 1
            )));
        }
        if !(0..=255).contains(&p) {
            return Err(AsusFanError::InvalidCurve(format!(
                "Invalid PWM at point #{}: {p} (0..=255)",
                idx + 1
            )));
        }
        if t < prev_t {
            return Err(AsusFanError::InvalidCurve(format!(
                "Non-monotonic temperature at point #{}: {t} < {prev_t}",
                idx + 1
            )));
        }
        if p < prev_p {
            return Err(AsusFanError::InvalidCurve(format!(
                "Non-monotonic PWM at point #{}: {p} < {prev_p}",
                idx + 1
            )));
        }
        prev_t = t;
        prev_p = p;
        normalized.push((t, p));
    }
    Ok(normalized)
}

/// Linearly interpolate PWM at `temp_c`, clamped at endpoints.
/// When duplicate temperatures exist, returns the highest PWM at that exact temperature.
pub fn interpolate_pwm(curve: &[(i32, i32)], temp_c: i32) -> Result<i32, AsusFanError> {
    let validated = validate_curve(curve)?;
    if temp_c < validated[0].0 {
        return Ok(validated[0].1);
    }
    if temp_c >= validated[validated.len() - 1].0 {
        return Ok(validated[validated.len() - 1].1);
    }

    // When duplicate temperatures exist, match the highest PWM at that exact temp.
    let mut exact_max: Option<i32> = None;
    for &(t, p) in &validated {
        if t == temp_c {
            exact_max = Some(exact_max.map_or(p, |cur| cur.max(p)));
        }
    }
    if let Some(p) = exact_max {
        return Ok(p);
    }

    for pair in validated.windows(2) {
        let (t0, p0) = pair[0];
        let (t1, p1) = pair[1];
        if t0 <= temp_c && temp_c <= t1 {
            if t1 == t0 {
                return Ok(p0.max(p1));
            }
            let ratio = (temp_c - t0) as f64 / (t1 - t0) as f64;
            // Use IEEE 754 round-half-to-even (banker's rounding) for deterministic PWM steps.
            let interpolated = (p0 as f64 + ratio * (p1 - p0) as f64).round_ties_even() as i32;
            return Ok(interpolated);
        }
    }

    Ok(validated[validated.len() - 1].1)
}

fn parse_pwm_channel_index(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("pwm")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn enforce_monotonic(points: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut result = Vec::with_capacity(points.len());
    let mut max_pwm = 0;
    for &(temp_c, pwm) in points {
        let clamped = pwm.max(max_pwm).min(255);
        max_pwm = clamped;
        result.push((temp_c, clamped));
    }
    result
}

/// Return the smallest integer percentage (`0..=100`) whose rounded PWM is `>= floor_pwm`.
pub fn min_allowed_pct_for_pwm(floor_pwm: i32) -> i32 {
    let clamped = floor_pwm.clamp(0, 255);
    (0..=100)
        .find(|&pct| (pct * 255 + 50) / 100 >= clamped)
        .unwrap_or(100)
}

/// Validate a candidate 8-point curve and enforce that every point meets or exceeds
/// the interpolated `factory_curve` PWM floor.
pub fn validate_curve_above_factory(
    candidate: &[(i32, i32)],
    factory_curve: &[(i32, i32)],
) -> Result<Vec<(i32, i32)>, AsusFanError> {
    let normalized = validate_curve(candidate)?;
    let validated_factory = validate_curve(factory_curve)?;

    for (idx, &(t, p)) in normalized.iter().enumerate() {
        let floor = interpolate_pwm(&validated_factory, t)?;
        if p < floor {
            return Err(AsusFanError::InvalidCurve(format!(
                "Point #{} ({t}°C) PWM {p} is below Factory Default floor {floor}",
                idx + 1
            )));
        }
    }
    Ok(normalized)
}

/// Generate `quiet`, `balanced`, `performance`, `user1`, and `user2` profiles for all
/// detected `pwm<N>` channels. `user1` is seeded from `balanced` and `user2` from `performance`.
pub fn generate_custom_profiles(
    factory_curves: &ChannelCurves,
) -> Result<ProfileCurves, AsusFanError> {
    let mut channels: Vec<(u32, String)> = factory_curves
        .keys()
        .filter_map(|key| parse_pwm_channel_index(key).map(|idx| (idx, key.clone())))
        .collect();
    channels.sort_by_key(|(idx, _)| *idx);

    if channels.is_empty() {
        return Err(AsusFanError::InvalidCurve(
            "No pwm<N> factory curves provided".to_string(),
        ));
    }

    let mut validated_factory = BTreeMap::new();
    for (_, ch) in &channels {
        validated_factory.insert(ch.clone(), validate_curve(&factory_curves[ch])?);
    }

    let mut quiet = BTreeMap::new();
    let mut balanced = BTreeMap::new();
    let mut performance = BTreeMap::new();

    for (_, ch) in &channels {
        let quiet_points: Vec<(i32, i32)> = base_curve_for_channel("quiet", ch)?
            .iter()
            .map(|&(t, pct)| Ok((t, pct_to_pwm(pct)?)))
            .collect::<Result<Vec<_>, AsusFanError>>()?;
        quiet.insert(ch.clone(), validate_curve(&quiet_points)?);

        let factory_curve = &validated_factory[ch];
        let mut bal_raw = Vec::with_capacity(POINT_COUNT);
        for &(t, pct) in base_curve_for_channel("balanced", ch)? {
            let lifted = pct_to_pwm(pct)?
                .max(interpolate_pwm(factory_curve, t)?)
                .min(255);
            bal_raw.push((t, lifted));
        }
        let bal_curve = validate_curve(&enforce_monotonic(&bal_raw))?;
        balanced.insert(ch.clone(), bal_curve.clone());

        let mut perf_raw = Vec::with_capacity(POINT_COUNT);
        for &(t, pct) in base_curve_for_channel("performance", ch)? {
            let lifted = pct_to_pwm(pct)?
                .max(interpolate_pwm(factory_curve, t)?)
                .max(interpolate_pwm(&bal_curve, t)?)
                .min(255);
            perf_raw.push((t, lifted));
        }
        performance.insert(ch.clone(), validate_curve(&enforce_monotonic(&perf_raw))?);
    }

    let user1 = balanced.clone();
    let user2 = performance.clone();

    Ok(BTreeMap::from([
        ("quiet".to_string(), quiet),
        ("balanced".to_string(), balanced),
        ("performance".to_string(), performance),
        ("user1".to_string(), user1),
        ("user2".to_string(), user2),
    ]))
}

fn normalize_unique_channels(channels: &[String]) -> Result<Vec<String>, AsusFanError> {
    if channels.is_empty() {
        return Err(AsusFanError::InvalidCurve(
            "No fan channels provided".to_string(),
        ));
    }
    let sorted = sort_channel_names(channels)?;
    if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(AsusFanError::InvalidCurve(format!(
            "Duplicate fan channel in {channels:?}"
        )));
    }
    Ok(sorted)
}

/// Validate curves for `channels` and serialize an [`ExportedProfile`] as pretty JSON.
pub fn serialize_profile_export(
    name: &str,
    channels: &[String],
    curves: &ChannelCurves,
) -> Result<Vec<u8>, AsusFanError> {
    let sorted_channels = normalize_unique_channels(channels)?;
    let mut validated_curves = ChannelCurves::new();
    for ch in &sorted_channels {
        let points = curves.get(ch).ok_or_else(|| {
            AsusFanError::InvalidCurve(format!("Missing curve for channel {ch:?}"))
        })?;
        validated_curves.insert(ch.clone(), validate_curve(points)?);
    }

    let payload = ExportedProfile {
        format: EXPORT_FORMAT_ID.to_string(),
        version: EXPORT_FORMAT_VERSION,
        name: name.to_string(),
        channels: sorted_channels,
        curves: validated_curves,
    };

    serde_json::to_vec_pretty(&payload).map_err(|err| {
        AsusFanError::InvalidCurve(format!("Failed to serialize profile JSON: {err}"))
    })
}

/// Parse and validate an imported profile JSON payload against `expected_channels`
/// and the `factory_curves` safety floor.
pub fn parse_and_validate_profile_import(
    bytes: &[u8],
    expected_channels: &[String],
    factory_curves: &ChannelCurves,
) -> Result<ExportedProfile, AsusFanError> {
    if bytes.len() > MAX_IMPORT_FILE_BYTES {
        return Err(AsusFanError::InvalidCurve(format!(
            "Imported profile exceeds maximum size of {MAX_IMPORT_FILE_BYTES} bytes"
        )));
    }

    let profile: ExportedProfile = serde_json::from_slice(bytes)
        .map_err(|err| AsusFanError::InvalidCurve(format!("Invalid profile JSON: {err}")))?;

    if profile.format != EXPORT_FORMAT_ID {
        return Err(AsusFanError::InvalidCurve(format!(
            "Unsupported profile format {:?} (expected {:?})",
            profile.format, EXPORT_FORMAT_ID
        )));
    }
    if profile.version != EXPORT_FORMAT_VERSION {
        return Err(AsusFanError::InvalidCurve(format!(
            "Unsupported profile version {} (expected {EXPORT_FORMAT_VERSION})",
            profile.version
        )));
    }

    let sorted_expected = normalize_unique_channels(expected_channels)?;
    let sorted_profile_channels = normalize_unique_channels(&profile.channels)?;
    if sorted_profile_channels != sorted_expected {
        return Err(AsusFanError::InvalidCurve(format!(
            "Channel mismatch: profile lists {sorted_profile_channels:?}, expected {sorted_expected:?}"
        )));
    }

    let curve_keys: Vec<String> = profile.curves.keys().cloned().collect();
    let sorted_curve_keys = sort_channel_names(&curve_keys)?;
    if sorted_curve_keys != sorted_expected {
        return Err(AsusFanError::InvalidCurve(format!(
            "Channel mismatch: curves contain {sorted_curve_keys:?}, expected {sorted_expected:?}"
        )));
    }

    let mut validated_curves = ChannelCurves::new();
    for ch in expected_channels {
        let factory_curve = factory_curves.get(ch).ok_or_else(|| {
            AsusFanError::InvalidCurve(format!("Missing factory curve for channel {ch:?}"))
        })?;
        let validated = validate_curve_above_factory(&profile.curves[ch], factory_curve)?;
        validated_curves.insert(ch.clone(), validated);
    }

    Ok(ExportedProfile {
        format: profile.format,
        version: profile.version,
        name: profile.name,
        channels: expected_channels.to_vec(),
        curves: validated_curves,
    })
}
