//! Pure draft model and factory-floor validation for editable `user1` / `user2` fan curves.

use std::collections::BTreeMap;

use asus_fan_core::controller::{CurvePointJson, StatusPayload};
use asus_fan_core::curves::{
    interpolate_pwm, min_allowed_pct_for_pwm, pct_to_pwm, validate_curve_above_factory,
    ChannelCurves,
};

const MIN_TEMP_C: i32 = 0;
const MAX_TEMP_C: i32 = 105;
const MIN_PCT: i32 = 0;
const MAX_PCT: i32 = 100;

/// Editable draft holding `(temp_c, pct)` points per channel plus cached factory PWM floors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurveEditorDraft {
    channels: Vec<String>,
    points: BTreeMap<String, Vec<(i32, i32)>>,
    factory_curves: BTreeMap<String, Vec<(i32, i32)>>,
}

fn to_pwm_points(raw: &[CurvePointJson]) -> Vec<(i32, i32)> {
    raw.iter().map(|pt| (pt.temp_c, pt.pwm)).collect()
}

fn ceiling_clamp_points(
    raw: &[CurvePointJson],
    factory_pwm: &[(i32, i32)],
) -> Option<Vec<(i32, i32)>> {
    let mut clamped = Vec::with_capacity(raw.len());
    for pt in raw {
        let floor_pwm = interpolate_pwm(factory_pwm, pt.temp_c).ok()?;
        let floor_pct = min_allowed_pct_for_pwm(floor_pwm);
        let pct = pt.pct.clamp(MIN_PCT, MAX_PCT).max(floor_pct);
        clamped.push((pt.temp_c, pct));
    }
    Some(clamped)
}

impl CurveEditorDraft {
    /// Initialize a draft from `profile` inside `status`, ceiling-clamping each point
    /// to `min_allowed_pct_for_pwm(interpolate_pwm(factory_curve, temp_c))`.
    pub fn from_status(profile: &str, status: &StatusPayload) -> Option<Self> {
        let curves = status.curves.as_ref()?;
        let factory_map = curves.get("factory")?;
        let profile_map = curves.get(profile)?;

        let channels: Vec<String> = if !status.channels.is_empty() {
            status.channels.clone()
        } else {
            profile_map.keys().cloned().collect()
        };
        if channels.is_empty() {
            return None;
        }

        let mut points = BTreeMap::new();
        let mut factory_curves = BTreeMap::new();
        for ch in &channels {
            let factory_raw = factory_map.get(ch)?;
            let profile_raw = profile_map.get(ch)?;
            let factory_pwm = to_pwm_points(factory_raw);
            let clamped = ceiling_clamp_points(profile_raw, &factory_pwm)?;
            factory_curves.insert(ch.clone(), factory_pwm);
            points.insert(ch.clone(), clamped);
        }

        Some(Self {
            channels,
            points,
            factory_curves,
        })
    }

    /// Replace draft points from `builtin_profile` using the same factory ceiling clamp.
    /// Returns `false` without modifying `self` if the builtin or factory curves are missing.
    pub fn reset_from_builtin(&mut self, builtin_profile: &str, status: &StatusPayload) -> bool {
        let Some(curves) = status.curves.as_ref() else {
            return false;
        };
        let Some(factory_map) = curves.get("factory") else {
            return false;
        };
        let Some(builtin_map) = curves.get(builtin_profile) else {
            return false;
        };

        let mut new_points = BTreeMap::new();
        let mut new_factory = BTreeMap::new();
        for ch in &self.channels {
            let (Some(factory_raw), Some(builtin_raw)) = (factory_map.get(ch), builtin_map.get(ch))
            else {
                return false;
            };
            let factory_pwm = to_pwm_points(factory_raw);
            let Some(clamped) = ceiling_clamp_points(builtin_raw, &factory_pwm) else {
                return false;
            };
            new_factory.insert(ch.clone(), factory_pwm);
            new_points.insert(ch.clone(), clamped);
        }

        self.points = new_points;
        self.factory_curves = new_factory;
        true
    }

    /// Ordered fan channel identifiers in this draft.
    pub fn channels(&self) -> &[String] {
        &self.channels
    }

    /// `(temp_c, pct)` points for `channel`.
    pub fn points(&self, channel: &str) -> Option<&[(i32, i32)]> {
        self.points.get(channel).map(Vec::as_slice)
    }

    /// Minimum allowed integer percentage at `idx` required to meet the interpolated factory floor.
    pub fn factory_floor_pct(&self, channel: &str, idx: usize) -> Option<i32> {
        let &(temp_c, _) = self.points.get(channel)?.get(idx)?;
        let factory = self.factory_curves.get(channel)?;
        let floor_pwm = interpolate_pwm(factory, temp_c).ok()?;
        Some(min_allowed_pct_for_pwm(floor_pwm))
    }

    /// Return a human-readable violation message if row `idx` breaks bounds, monotonicity,
    /// or falls below the interpolated `Factory Default` curve.
    pub fn row_violation(&self, channel: &str, idx: usize) -> Option<String> {
        let pts = self.points.get(channel)?;
        let &(temp_c, pct) = pts.get(idx)?;

        if !(MIN_TEMP_C..=MAX_TEMP_C).contains(&temp_c) {
            return Some(format!(
                "Temperature {temp_c}°C is out of range ({MIN_TEMP_C}..={MAX_TEMP_C})"
            ));
        }
        if !(MIN_PCT..=MAX_PCT).contains(&pct) {
            return Some(format!(
                "Speed {pct}% is out of range ({MIN_PCT}..={MAX_PCT})"
            ));
        }
        if idx > 0 {
            let (prev_t, prev_p) = pts[idx - 1];
            if temp_c < prev_t {
                return Some(format!(
                    "Temperature {temp_c}°C is below previous {prev_t}°C"
                ));
            }
            if pct < prev_p {
                return Some(format!("Speed {pct}% is below previous {prev_p}%"));
            }
        }

        let factory = self.factory_curves.get(channel)?;
        let floor_pwm = match interpolate_pwm(factory, temp_c) {
            Ok(pwm) => pwm,
            Err(err) => return Some(err.to_string()),
        };
        let pwm = match pct_to_pwm(pct) {
            Ok(pwm) => pwm,
            Err(err) => return Some(err.to_string()),
        };
        if pwm < floor_pwm {
            let floor_pct = min_allowed_pct_for_pwm(floor_pwm);
            return Some(format!(
                "Below Factory Default floor ({floor_pct}% at {temp_c}°C)"
            ));
        }

        None
    }

    /// Return `true` if any point in any channel currently violates validation rules.
    pub fn has_any_violation(&self) -> bool {
        for ch in &self.channels {
            let Some(pts) = self.points.get(ch) else {
                return true;
            };
            if !self.factory_curves.contains_key(ch) {
                return true;
            }
            for idx in 0..pts.len() {
                if self.row_violation(ch, idx).is_some() {
                    return true;
                }
            }
        }
        false
    }

    /// Adjust the temperature of point `idx` within monotonic neighbor bounds `[prev..=next]`.
    pub fn step_temp(&mut self, channel: &str, idx: usize, delta: i32) {
        let Some(pts) = self.points.get_mut(channel) else {
            return;
        };
        if idx >= pts.len() {
            return;
        }
        let min_t = if idx == 0 { MIN_TEMP_C } else { pts[idx - 1].0 };
        let max_t = if idx + 1 >= pts.len() {
            MAX_TEMP_C
        } else {
            pts[idx + 1].0
        };
        pts[idx].0 = pts[idx].0.saturating_add(delta).clamp(min_t, max_t);
    }

    /// Adjust fan speed percentage of point `idx`.
    /// Positive steps clamp at `next_or_100`; negative steps stop at
    /// `max(prev_or_0, factory_floor_pct)` without silently auto-lifting violating points.
    pub fn step_pct(&mut self, channel: &str, idx: usize, delta: i32) {
        if delta == 0 {
            return;
        }
        let floor_p = self.factory_floor_pct(channel, idx).unwrap_or(MIN_PCT);
        let Some(pts) = self.points.get_mut(channel) else {
            return;
        };
        if idx >= pts.len() {
            return;
        }
        let cur = pts[idx].1;
        if delta > 0 {
            let max_p = if idx + 1 >= pts.len() {
                MAX_PCT
            } else {
                pts[idx + 1].1
            };
            if cur >= max_p {
                return;
            }
            pts[idx].1 = cur.saturating_add(delta).min(max_p);
        } else {
            let prev_p = if idx == 0 { MIN_PCT } else { pts[idx - 1].1 };
            let min_p = prev_p.max(floor_p);
            if cur <= min_p {
                return;
            }
            pts[idx].1 = cur.saturating_add(delta).max(min_p);
        }
    }

    /// Convert the draft into PWM curves and strictly validate every channel against
    /// `status`'s `Factory Default` curve.
    pub fn to_pwm_curves(&self, status: &StatusPayload) -> Result<ChannelCurves, String> {
        let factory_map = status
            .curves
            .as_ref()
            .and_then(|c| c.get("factory"))
            .ok_or_else(|| "Factory Default curve is not available".to_string())?;

        let mut out = ChannelCurves::new();
        for ch in &self.channels {
            let pts = self
                .points
                .get(ch)
                .ok_or_else(|| format!("Missing draft points for {ch}"))?;
            let factory_raw = factory_map
                .get(ch)
                .ok_or_else(|| format!("Missing Factory Default curve for {ch}"))?;
            let factory_pwm = to_pwm_points(factory_raw);

            let mut candidate = Vec::with_capacity(pts.len());
            for &(temp_c, pct) in pts {
                let pwm = pct_to_pwm(pct).map_err(|err| format!("{ch}: {err}"))?;
                candidate.push((temp_c, pwm));
            }
            let validated = validate_curve_above_factory(&candidate, &factory_pwm)
                .map_err(|err| format!("{ch}: {err}"))?;
            out.insert(ch.clone(), validated);
        }

        Ok(out)
    }
}
