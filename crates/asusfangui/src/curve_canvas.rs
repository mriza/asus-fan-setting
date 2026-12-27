//! Pure coordinate transforms, hit-testing, and polygon math for the interactive curve canvas.

pub const TEMP_MIN: f32 = 0.0;
pub const TEMP_MAX: f32 = 105.0;
pub const PCT_MIN: f32 = 0.0;
pub const PCT_MAX: f32 = 100.0;

pub const PLOT_PAD_LEFT: f32 = 40.0;
pub const PLOT_PAD_RIGHT: f32 = 16.0;
pub const PLOT_PAD_TOP: f32 = 14.0;
pub const PLOT_PAD_BOTTOM: f32 = 26.0;

pub const HIT_RADIUS_PX: f32 = 14.0;

/// Inner plot area rectangle inside the canvas bounds in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Compute the inner [`PlotRect`] by applying axis padding and clamping width/height to `>= 1.0`.
pub fn compute_plot_rect(origin_x: f32, origin_y: f32, total_w: f32, total_h: f32) -> PlotRect {
    PlotRect {
        x: origin_x + PLOT_PAD_LEFT,
        y: origin_y + PLOT_PAD_TOP,
        w: (total_w - PLOT_PAD_LEFT - PLOT_PAD_RIGHT).max(1.0),
        h: (total_h - PLOT_PAD_TOP - PLOT_PAD_BOTTOM).max(1.0),
    }
}

/// Map `(temp_c, pct)` data coordinates to pixel coordinates inside `plot`.
pub fn data_to_plot(plot: PlotRect, temp_c: f32, pct: f32) -> (f32, f32) {
    let tx = ((temp_c - TEMP_MIN) / (TEMP_MAX - TEMP_MIN)).clamp(0.0, 1.0);
    let ty = ((pct - PCT_MIN) / (PCT_MAX - PCT_MIN)).clamp(0.0, 1.0);
    (plot.x + tx * plot.w, plot.y + (1.0 - ty) * plot.h)
}

/// Map pixel coordinates `(px, py)` back to rounded integer `(temp_c, pct)` clamped to axis bounds.
pub fn plot_to_data(plot: PlotRect, px: f32, py: f32) -> (i32, i32) {
    let tx = ((px - plot.x) / plot.w.max(1.0)).clamp(0.0, 1.0);
    let ty = (1.0 - (py - plot.y) / plot.h.max(1.0)).clamp(0.0, 1.0);
    let temp_c = (TEMP_MIN + tx * (TEMP_MAX - TEMP_MIN))
        .round()
        .clamp(TEMP_MIN, TEMP_MAX) as i32;
    let pct = (PCT_MIN + ty * (PCT_MAX - PCT_MIN))
        .round()
        .clamp(PCT_MIN, PCT_MAX) as i32;
    (temp_c, pct)
}

/// Return the index of the closest point within [`HIT_RADIUS_PX`], tie-breaking to lowest index.
pub fn hit_test_point(plot: PlotRect, points: &[(i32, i32)], px: f32, py: f32) -> Option<usize> {
    let max_dist_sq = HIT_RADIUS_PX * HIT_RADIUS_PX;
    let mut best: Option<(usize, f32)> = None;
    for (idx, &(temp_c, pct)) in points.iter().enumerate() {
        let (cx, cy) = data_to_plot(plot, temp_c as f32, pct as f32);
        let dx = px - cx;
        let dy = py - cy;
        let dist_sq = dx * dx + dy * dy;
        if dist_sq <= max_dist_sq && best.is_none_or(|(_, best_d)| dist_sq < best_d) {
            best = Some((idx, dist_sq));
        }
    }
    best.map(|(idx, _)| idx)
}

fn pwm_to_pct_f32(pwm: i32) -> f32 {
    (pwm.clamp(0, 255) as f32) * 100.0 / 255.0
}

/// Build the Factory Default PWM reference polyline clamped to `0°C..=105°C`.
pub fn factory_reference_polyline(plot: PlotRect, factory_pwm: &[(i32, i32)]) -> Vec<(f32, f32)> {
    let (Some(&(first_t, first_pwm)), Some(&(last_t, last_pwm))) =
        (factory_pwm.first(), factory_pwm.last())
    else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(factory_pwm.len() + 2);
    if (first_t as f32) > TEMP_MIN {
        out.push(data_to_plot(plot, TEMP_MIN, pwm_to_pct_f32(first_pwm)));
    }
    for &(temp_c, pwm) in factory_pwm {
        out.push(data_to_plot(plot, temp_c as f32, pwm_to_pct_f32(pwm)));
    }
    if (last_t as f32) < TEMP_MAX {
        out.push(data_to_plot(plot, TEMP_MAX, pwm_to_pct_f32(last_pwm)));
    }
    out
}

/// Build the closed pixel polygon covering the region below the Factory Default PWM curve.
/// Matches `interpolate_pwm` endpoint clamping from `0°C` through `105°C`.
pub fn forbidden_floor_polygon(
    plot: PlotRect,
    factory_pwm_points: &[(i32, i32)],
) -> Vec<(f32, f32)> {
    let ref_line = factory_reference_polyline(plot, factory_pwm_points);
    if ref_line.is_empty() {
        return Vec::new();
    }

    let mut poly = Vec::with_capacity(ref_line.len() + 2);
    poly.push((plot.x, plot.y + plot.h));
    poly.extend(ref_line);
    poly.push((plot.x + plot.w, plot.y + plot.h));
    poly
}
