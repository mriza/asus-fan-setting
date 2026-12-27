//! Single-instance Settings window (`General` polling interval and `Fan Curves` canvas editor).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use asus_fan_core::controller::StatusPayload;
use asus_fan_core::curves::{
    parse_and_validate_profile_import, ChannelCurves, MAX_IMPORT_FILE_BYTES,
};
use asus_fan_core::watcher::{read_watch_service_state, ServiceState};
use gpui::{
    bounds, canvas, div, point, prelude::*, px, quad, rgb, rgba, size, BorderStyle, Context,
    Corners, Edges, Entity, FocusHandle, FontWeight, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, PathPromptOptions, SharedString, TextAlign, TextRun, Window,
};

use crate::app::{
    channel_header, format_command_error, installed_gui_path, installed_icon_path,
    run_privileged_cmd_with_stdin, FanSwitcherApp,
};
use crate::autostart::{resolve_autostart_path, sync_autostart_file};
use crate::curve_canvas::{
    compute_plot_rect, data_to_plot, forbidden_floor_polygon, hit_test_point, plot_to_data,
    PlotRect, PLOT_PAD_LEFT, TEMP_MAX, TEMP_MIN,
};
use crate::curve_editor::{
    factory_curves_fingerprint, format_save_profile_feedback, CurveEditorDraft,
};
use crate::settings_store::{
    save_settings, GuiSettings, ThemeMode, MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS,
    POLL_PRESETS,
};
use crate::theme::ThemePalette;
use crate::views::CloseWindow;

// Temporary adapter until Task 7 replaces settings_view.rs with settings/.
const LEGACY_DARK: ThemePalette = ThemePalette::dark();
const BG_BTN_PRIMARY: u32 = LEGACY_DARK.bg_btn_primary;
const BG_CARD: u32 = LEGACY_DARK.bg_card;
const BG_CARD_ALT: u32 = LEGACY_DARK.bg_card_alt;
const BG_ERROR_ROW: u32 = LEGACY_DARK.bg_error_row;
const BG_HOVER: u32 = LEGACY_DARK.bg_hover;
const BG_MENU: u32 = LEGACY_DARK.bg_menu;
const BG_ROOT: u32 = LEGACY_DARK.bg_root;
const BG_WARN_BOX: u32 = LEGACY_DARK.bg_warn_box;
const BORDER_ERROR: u32 = LEGACY_DARK.border_error;
const BORDER_SUBTLE: u32 = LEGACY_DARK.border_subtle;
const BORDER_WARN: u32 = LEGACY_DARK.border_warn;
const TEXT_ACCENT: u32 = LEGACY_DARK.text_accent;
const TEXT_ERROR: u32 = LEGACY_DARK.text_error;
const TEXT_MUTED: u32 = LEGACY_DARK.text_muted;
const TEXT_PRIMARY: u32 = LEGACY_DARK.text_primary;
const TEXT_SECONDARY: u32 = LEGACY_DARK.text_secondary;
const TEXT_SUCCESS: u32 = LEGACY_DARK.text_success;
const TEXT_WARN: u32 = LEGACY_DARK.text_warn;

fn button_primary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    crate::widgets::button_primary(id, label, enabled, &LEGACY_DARK)
}

fn button_secondary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    crate::widgets::button_secondary(id, label, enabled, &LEGACY_DARK)
}

const PROFILE_PILLS: [(&str, &str); 6] = [
    ("factory", "Factory"),
    ("quiet", "Quiet"),
    ("balanced", "Balanced"),
    ("performance", "Performance"),
    ("user1", "User 1 ✎"),
    ("user2", "User 2 ✎"),
];

const CANVAS_HEIGHT_PX: f32 = 250.0;
const Y_GRID_TICKS: [i32; 5] = [0, 25, 50, 75, 100];
const X_GRID_TICKS: [i32; 6] = [0, 20, 40, 60, 80, 100];

const COLOR_FORBIDDEN_FILL: u32 = 0xb91c1c2e;
const COLOR_FACTORY_DASH: u32 = 0xf87171b3;
const COLOR_ACTIVE_FILL: u32 = 0x2563eb33;
const COLOR_FACTORY_FILL: u32 = 0x8e96a424;
const COLOR_CROSSHAIR_ACTIVE: u32 = 0x60a5fa55;
const COLOR_CROSSHAIR_FACTORY: u32 = 0x8e96a455;
const COLOR_GRIDLINE: u32 = 0x32384699;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    FanCurves,
}

fn is_editable_profile(profile: &str) -> bool {
    matches!(profile, "user1" | "user2")
}

fn profile_display_name(profile: &str) -> &'static str {
    match profile {
        "factory" => "Factory Default",
        "quiet" => "Quiet",
        "balanced" => "Balanced",
        "performance" => "Performance",
        "user1" => "User 1",
        "user2" => "User 2",
        _ => "Profile",
    }
}

fn default_seed_for_editable(profile: &str) -> &'static str {
    if profile == "user2" {
        "performance"
    } else {
        "balanced"
    }
}

fn resolve_default_dialog_dir() -> PathBuf {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn extract_factory_channel_curves(
    status: &StatusPayload,
) -> Result<(Vec<String>, ChannelCurves), String> {
    let factory_map = status
        .curves
        .as_ref()
        .and_then(|c| c.get("factory"))
        .ok_or_else(|| "Factory Default curve is not available.".to_string())?;
    let channels: Vec<String> = if !status.channels.is_empty() {
        status.channels.clone()
    } else {
        factory_map.keys().cloned().collect()
    };
    if channels.is_empty() {
        return Err("No fan channels available.".to_string());
    }
    let mut factory_curves = ChannelCurves::new();
    for ch in &channels {
        let raw = factory_map
            .get(ch)
            .ok_or_else(|| format!("Missing Factory Default curve for {ch}."))?;
        factory_curves.insert(
            ch.clone(),
            raw.iter().map(|pt| (pt.temp_c, pt.pwm)).collect(),
        );
    }
    Ok((channels, factory_curves))
}

fn service_state_badge(state: Option<ServiceState>) -> (&'static str, u32, u32, u32) {
    match state {
        Some(ServiceState::Active) => ("Active", TEXT_SUCCESS, BG_MENU, BORDER_SUBTLE),
        Some(ServiceState::Inactive) => ("Inactive", TEXT_MUTED, BG_MENU, BORDER_SUBTLE),
        Some(ServiceState::Failed) => ("Failed", TEXT_ERROR, BG_ERROR_ROW, BORDER_ERROR),
        Some(ServiceState::Unknown) => ("Unknown", TEXT_WARN, BG_WARN_BOX, BORDER_WARN),
        None => ("Checking…", TEXT_MUTED, BG_MENU, BORDER_SUBTLE),
    }
}

fn tray_host_badge(available: bool) -> (&'static str, u32, u32, u32) {
    if available {
        ("Connected", TEXT_SUCCESS, BG_MENU, BORDER_SUBTLE)
    } else {
        ("Unavailable", TEXT_WARN, BG_WARN_BOX, BORDER_WARN)
    }
}

fn build_poll_interval_settings(
    raw_secs: u64,
    minimize_to_tray: bool,
    start_minimized: bool,
) -> GuiSettings {
    GuiSettings {
        version: 1,
        poll_interval_secs: raw_secs.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS),
        minimize_to_tray,
        start_minimized,
        theme: ThemeMode::default(),
    }
}

fn current_gui_settings(app: &FanSwitcherApp) -> GuiSettings {
    build_poll_interval_settings(
        app.poll_interval_secs.load(Ordering::Relaxed),
        app.minimize_to_tray,
        app.start_minimized,
    )
}

fn persist_minimize_to_tray(
    settings_path: Option<&Path>,
    settings: &GuiSettings,
) -> (bool, String) {
    let Some(path) = settings_path else {
        return (
            true,
            "Updated in memory only (could not resolve settings.json path).".to_string(),
        );
    };
    match save_settings(path, settings) {
        Ok(()) => {
            let msg = if settings.minimize_to_tray {
                "Saved — closing the window minimizes to the system tray."
            } else {
                "Saved — closing the window exits the app."
            };
            (false, msg.to_string())
        }
        Err(err) => (true, format!("Failed to save settings.json: {err}")),
    }
}

fn persist_start_minimized(
    settings_path: Option<&Path>,
    settings: &GuiSettings,
    autostart_path: Option<&Path>,
    exec_path: Option<&Path>,
    icon_path: Option<&Path>,
) -> (bool, String) {
    let Some(auto_path) = autostart_path else {
        return (
            true,
            "Could not resolve autostart directory path.".to_string(),
        );
    };
    if settings.start_minimized && exec_path.is_none() {
        return (
            true,
            "Could not resolve asusfangui executable path for autostart.".to_string(),
        );
    }
    let exec = exec_path.unwrap_or_else(|| Path::new("asusfangui"));
    let icon = icon_path.unwrap_or_else(|| Path::new("asusfangui"));
    if let Err(err) = sync_autostart_file(auto_path, settings.start_minimized, exec, icon) {
        return (true, format!("Failed to update autostart entry: {err}"));
    }

    let Some(path) = settings_path else {
        return (true, "Could not resolve settings.json path.".to_string());
    };
    if let Err(err) = save_settings(path, settings) {
        return (true, format!("Failed to save settings.json: {err}"));
    }

    let msg = if settings.start_minimized {
        "Saved — will start minimized in system tray on login."
    } else {
        "Saved — login autostart disabled."
    };
    (false, msg.to_string())
}

fn tray_toggle_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    checked: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2p5()
        .py_2()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .bg(rgb(BG_CARD_ALT))
        .flex()
        .items_start()
        .gap_2p5()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .child(
            div()
                .mt_0p5()
                .w(px(16.0))
                .h(px(16.0))
                .flex_shrink_0()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if checked {
                    BG_BTN_PRIMARY
                } else {
                    BORDER_SUBTLE
                }))
                .bg(rgb(if checked { BG_BTN_PRIMARY } else { BG_MENU }))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(TEXT_PRIMARY))
                .when(checked, |el| el.child("✓")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(description),
                ),
        )
}

fn stepper_button(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let mut el = div()
        .id(id.into())
        .px_2()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .bg(rgb(BG_MENU))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_PRIMARY))
        .child(label);
    if enabled {
        el = el.cursor_pointer().hover(|s| s.bg(rgb(BG_HOVER)));
    } else {
        el = el.opacity(0.4);
    }
    el
}

fn build_stroke_polyline(
    pts: &[(f32, f32)],
    width: f32,
    dash: Option<&[f32]>,
) -> Option<gpui::Path> {
    if pts.len() < 2 {
        return None;
    }
    let mut builder = PathBuilder::stroke(px(width));
    if let Some(d) = dash {
        let pixels: Vec<_> = d.iter().map(|&v| px(v)).collect();
        builder = builder.dash_array(&pixels);
    }
    builder.move_to(point(px(pts[0].0), px(pts[0].1)));
    for &(x, y) in &pts[1..] {
        builder.line_to(point(px(x), px(y)));
    }
    builder.build().ok()
}

fn build_fill_polygon(pts: &[(f32, f32)]) -> Option<gpui::Path> {
    if pts.len() < 3 {
        return None;
    }
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(pts[0].0), px(pts[0].1)));
    for &(x, y) in &pts[1..] {
        builder.line_to(point(px(x), px(y)));
    }
    builder.close();
    builder.build().ok()
}

fn paint_axis_label(
    window: &mut Window,
    cx: &mut gpui::App,
    text: String,
    origin: (f32, f32),
    align: TextAlign,
    align_width: f32,
    color: Hsla,
) {
    let font = window.text_style().font();
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(10.0), &[run], None);
    let _ = line.paint(
        point(px(origin.0), px(origin.1)),
        px(12.0),
        align,
        Some(px(align_width)),
        window,
        cx,
    );
}

fn factory_reference_polyline(plot: PlotRect, factory_pwm: &[(i32, i32)]) -> Vec<(f32, f32)> {
    let (Some(&(first_t, first_pwm)), Some(&(last_t, last_pwm))) =
        (factory_pwm.first(), factory_pwm.last())
    else {
        return Vec::new();
    };
    let to_pct = |pwm: i32| (pwm.clamp(0, 255) as f32) * 100.0 / 255.0;
    let mut out = Vec::with_capacity(factory_pwm.len() + 2);
    if (first_t as f32) > TEMP_MIN {
        out.push(data_to_plot(plot, TEMP_MIN, to_pct(first_pwm)));
    }
    for &(t, pwm) in factory_pwm {
        out.push(data_to_plot(plot, t as f32, to_pct(pwm)));
    }
    if (last_t as f32) < TEMP_MAX {
        out.push(data_to_plot(plot, TEMP_MAX, to_pct(last_pwm)));
    }
    out
}

/// GPUI view for the Settings window (`General` and `Fan Curves` tabs).
pub struct SettingsView {
    app: Entity<FanSwitcherApp>,
    focus_handle: FocusHandle,
    active_tab: SettingsTab,
    poll_save_status: Option<(bool, String)>,
    tray_save_status: Option<(bool, String)>,
    selected_profile: String,
    selected_channel: String,
    selected_point_idx: usize,
    dragging_point: Option<usize>,
    last_plot_rect: Rc<Cell<Option<PlotRect>>>,
    watch_service_state: Option<ServiceState>,
    last_initialized: bool,
    last_factory_fingerprint: Option<BTreeMap<String, Vec<(i32, i32)>>>,
    draft: Option<CurveEditorDraft>,
    curve_save_status: Option<(bool, String)>,
    saving: bool,
}

impl SettingsView {
    pub fn new(
        app: Entity<FanSwitcherApp>,
        initial_status: StatusPayload,
        focus_handle: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&app, |this, app, cx| {
            let status = app.read(cx).status.clone();
            let now_initialized = status.initialized;
            let now_fp = factory_curves_fingerprint(&status);

            if !this.last_initialized && now_initialized {
                if is_editable_profile(&this.selected_profile) {
                    this.draft = CurveEditorDraft::from_status(&this.selected_profile, &status);
                    this.dragging_point = None;
                    this.clamp_selected_point();
                }
            } else if this.last_initialized && !now_initialized {
                this.draft = None;
                this.dragging_point = None;
                this.curve_save_status = None;
                this.selected_point_idx = 0;
            } else if now_initialized
                && now_fp != this.last_factory_fingerprint
                && is_editable_profile(&this.selected_profile)
            {
                this.draft = CurveEditorDraft::from_status(&this.selected_profile, &status);
                this.dragging_point = None;
                this.clamp_selected_point();
                this.curve_save_status = Some((
                    false,
                    "Factory Default curve changed; draft reloaded.".to_string(),
                ));
            }

            this.last_initialized = now_initialized;
            this.last_factory_fingerprint = now_fp;
            cx.notify();
        })
        .detach();

        let (svc_tx, svc_rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = svc_tx.send(read_watch_service_state());
        });
        cx.spawn(async move |weak, cx| {
            let state = loop {
                match svc_rx.try_recv() {
                    Ok(s) => break s,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.watch_service_state = Some(state);
                cx.notify();
            });
        })
        .detach();

        let selected_channel = initial_status
            .channels
            .first()
            .cloned()
            .unwrap_or_else(|| "pwm1".to_string());
        let last_initialized = initial_status.initialized;
        let last_factory_fingerprint = factory_curves_fingerprint(&initial_status);

        Self {
            app,
            focus_handle,
            active_tab: SettingsTab::General,
            poll_save_status: None,
            tray_save_status: None,
            selected_profile: "factory".to_string(),
            selected_channel,
            selected_point_idx: 0,
            dragging_point: None,
            last_plot_rect: Rc::new(Cell::new(None)),
            watch_service_state: None,
            last_initialized,
            last_factory_fingerprint,
            draft: None,
            curve_save_status: None,
            saving: false,
        }
    }

    fn clamp_selected_point(&mut self) {
        let count = self
            .draft
            .as_ref()
            .and_then(|d| d.points(&self.selected_channel))
            .map(|pts| pts.len())
            .unwrap_or(0);
        if count == 0 {
            self.selected_point_idx = 0;
        } else if self.selected_point_idx >= count {
            self.selected_point_idx = count - 1;
        }
    }

    fn set_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.active_tab != tab {
            self.active_tab = tab;
            self.dragging_point = None;
            if tab == SettingsTab::FanCurves {
                self.sync_selected_channel_from_app(cx);
            }
            cx.notify();
        }
    }

    fn sync_selected_channel_from_app(&mut self, cx: &Context<Self>) {
        let channels = self.app.read(cx).status.channels.clone();
        if !channels.is_empty() && !channels.contains(&self.selected_channel) {
            self.selected_channel = channels[0].clone();
        }
    }

    fn apply_poll_interval(&mut self, raw_secs: u64, cx: &mut Context<Self>) {
        let secs = raw_secs.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        let (settings_path, settings) = self.app.update(cx, |app, cx| {
            app.set_poll_interval_secs(secs);
            cx.notify();
            (
                app.settings_path.clone(),
                build_poll_interval_settings(secs, app.minimize_to_tray, app.start_minimized),
            )
        });

        let Some(path) = settings_path else {
            self.poll_save_status = Some((
                true,
                "Updated in memory only (could not resolve settings.json path).".to_string(),
            ));
            cx.notify();
            return;
        };

        match save_settings(&path, &settings) {
            Ok(()) => {
                self.poll_save_status = Some((false, format!("Saved — polling every {secs}s.")));
            }
            Err(err) => {
                self.poll_save_status =
                    Some((true, format!("Failed to save settings.json: {err}")));
            }
        }
        cx.notify();
    }

    fn toggle_minimize_to_tray(&mut self, cx: &mut Context<Self>) {
        let (settings_path, next, settings) = {
            let app = self.app.read(cx);
            let next = !app.minimize_to_tray;
            let mut settings = current_gui_settings(app);
            settings.minimize_to_tray = next;
            (app.settings_path.clone(), next, settings)
        };

        let result = persist_minimize_to_tray(settings_path.as_deref(), &settings);
        if !result.0 || settings_path.is_none() {
            self.app.update(cx, |app, cx| {
                app.set_minimize_to_tray(next);
                cx.notify();
            });
        }
        self.tray_save_status = Some(result);
        cx.notify();
    }

    fn toggle_start_minimized(&mut self, cx: &mut Context<Self>) {
        let (settings_path, next, settings) = {
            let app = self.app.read(cx);
            let next = !app.start_minimized;
            let mut settings = current_gui_settings(app);
            settings.start_minimized = next;
            (app.settings_path.clone(), next, settings)
        };

        let autostart_path = resolve_autostart_path();
        let exec_path = installed_gui_path()
            .filter(|p| p.is_file())
            .or_else(|| env::current_exe().ok());
        let icon_path = installed_icon_path().filter(|p| p.is_file());

        let result = persist_start_minimized(
            settings_path.as_deref(),
            &settings,
            autostart_path.as_deref(),
            exec_path.as_deref(),
            icon_path.as_deref(),
        );
        if !result.0 {
            self.app.update(cx, |app, cx| {
                app.set_start_minimized(next);
                cx.notify();
            });
        }
        self.tray_save_status = Some(result);
        cx.notify();
    }

    fn select_profile(&mut self, profile: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.selected_profile = profile.to_string();
        self.selected_point_idx = 0;
        self.dragging_point = None;
        self.curve_save_status = None;
        self.sync_selected_channel_from_app(cx);

        if is_editable_profile(profile) {
            let status = self.app.read(cx).status.clone();
            self.draft = CurveEditorDraft::from_status(profile, &status);
            if let Some(draft) = &self.draft {
                if !draft.channels().is_empty()
                    && !draft.channels().contains(&self.selected_channel)
                {
                    self.selected_channel = draft.channels()[0].clone();
                }
            }
        } else {
            self.draft = None;
        }
        cx.notify();
    }

    fn select_channel(&mut self, channel: &str, cx: &mut Context<Self>) {
        if self.selected_channel != channel {
            self.selected_channel = channel.to_string();
            self.selected_point_idx = 0;
            self.dragging_point = None;
            cx.notify();
        }
    }

    fn select_point_offset(&mut self, delta: isize, total: usize, cx: &mut Context<Self>) {
        if total == 0 {
            self.selected_point_idx = 0;
            return;
        }
        let next = (self.selected_point_idx as isize + delta).clamp(0, total as isize - 1) as usize;
        if next != self.selected_point_idx {
            self.selected_point_idx = next;
            cx.notify();
        }
    }

    fn step_temp(&mut self, idx: usize, delta: i32, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(draft) = &mut self.draft {
            draft.step_temp(&self.selected_channel, idx, delta);
            self.curve_save_status = None;
            cx.notify();
        }
    }

    fn step_pct(&mut self, idx: usize, delta: i32, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(draft) = &mut self.draft {
            draft.step_pct(&self.selected_channel, idx, delta);
            self.curve_save_status = None;
            cx.notify();
        }
    }

    fn reset_draft_to_seed(&mut self, cx: &mut Context<Self>) {
        if self.saving || !is_editable_profile(&self.selected_profile) {
            return;
        }
        let seed = default_seed_for_editable(&self.selected_profile);
        let status = self.app.read(cx).status.clone();
        if let Some(draft) = &mut self.draft {
            if draft.reset_from_builtin(seed, &status) {
                self.dragging_point = None;
                self.clamp_selected_point();
                self.curve_save_status = Some((
                    false,
                    format!(
                        "Reset draft to {} (factory-floor clamped). Click Save to apply.",
                        profile_display_name(seed)
                    ),
                ));
            } else {
                self.curve_save_status = Some((
                    true,
                    format!(
                        "Could not reset draft from {} curve.",
                        profile_display_name(seed)
                    ),
                ));
            }
            cx.notify();
        }
    }

    fn discard_draft(&mut self, cx: &mut Context<Self>) {
        if self.saving || !is_editable_profile(&self.selected_profile) {
            return;
        }
        let status = self.app.read(cx).status.clone();
        self.draft = CurveEditorDraft::from_status(&self.selected_profile, &status);
        self.dragging_point = None;
        self.clamp_selected_point();
        self.curve_save_status = Some((false, "Discarded unsaved edits.".to_string()));
        cx.notify();
    }

    fn export_profile(&mut self, cx: &mut Context<Self>) {
        if self.saving || !is_editable_profile(&self.selected_profile) {
            return;
        }
        let Some(draft) = &self.draft else {
            return;
        };
        let status = self.app.read(cx).status.clone();
        let bytes = match draft.to_export_payload(&self.selected_profile, &status) {
            Ok(b) => b,
            Err(err) => {
                self.curve_save_status = Some((true, format!("Export failed: {err}")));
                cx.notify();
                return;
            }
        };

        let dir = resolve_default_dialog_dir();
        let suggested = format!("asus-fan-{}.json", self.selected_profile);
        let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |weak, cx| {
            let prompt_res = rx.await;
            match prompt_res {
                Ok(Ok(Some(path))) => {
                    let (wtx, wrx) = mpsc::channel();
                    thread::spawn(move || {
                        let _ = wtx.send(fs::write(&path, &bytes));
                    });
                    let write_res = loop {
                        match wrx.try_recv() {
                            Ok(r) => break r,
                            Err(mpsc::TryRecvError::Empty) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(20))
                                    .await;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        }
                    };
                    let _ = weak.update(cx, |this, cx| {
                        match write_res {
                            Ok(()) => {
                                this.curve_save_status =
                                    Some((false, "Exported profile JSON.".to_string()));
                            }
                            Err(err) => {
                                this.curve_save_status =
                                    Some((true, format!("Export failed: {err}")));
                            }
                        }
                        cx.notify();
                    });
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    let _ = weak.update(cx, |this, cx| {
                        this.curve_save_status =
                            Some((true, format!("Export dialog failed: {err}")));
                        cx.notify();
                    });
                }
                Err(_) => {}
            }
        })
        .detach();
    }

    fn import_profile(&mut self, cx: &mut Context<Self>) {
        if self.saving || !is_editable_profile(&self.selected_profile) {
            return;
        }
        let status = self.app.read(cx).status.clone();
        let target_profile = self.selected_profile.clone();
        let start_fp = factory_curves_fingerprint(&status);
        let (expected_channels, factory_curves) = match extract_factory_channel_curves(&status) {
            Ok(v) => v,
            Err(err) => {
                self.curve_save_status = Some((true, format!("Import failed: {err}")));
                cx.notify();
                return;
            }
        };

        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Fan Profile JSON".into()),
        });
        cx.spawn(async move |weak, cx| {
            let prompt_res = rx.await;
            match prompt_res {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    let (rtx, rrx) = mpsc::channel();
                    thread::spawn(move || {
                        let outcome = (|| -> Result<CurveEditorDraft, String> {
                            let file = fs::File::open(&path)
                                .map_err(|err| format!("Cannot open file: {err}"))?;
                            let meta = file
                                .metadata()
                                .map_err(|err| format!("Cannot read file metadata: {err}"))?;
                            if !meta.is_file() {
                                return Err("Selected path is not a regular file.".to_string());
                            }
                            let mut bytes = Vec::new();
                            file.take((MAX_IMPORT_FILE_BYTES + 1) as u64)
                                .read_to_end(&mut bytes)
                                .map_err(|err| format!("Cannot read file: {err}"))?;
                            if bytes.len() > MAX_IMPORT_FILE_BYTES {
                                return Err(format!(
                                    "File exceeds maximum size of {MAX_IMPORT_FILE_BYTES} bytes."
                                ));
                            }
                            let exported = parse_and_validate_profile_import(
                                &bytes,
                                &expected_channels,
                                &factory_curves,
                            )
                            .map_err(|err| err.to_string())?;
                            CurveEditorDraft::from_imported_curves(&exported.curves, &status)
                        })();
                        let _ = rtx.send(outcome);
                    });

                    let import_res = loop {
                        match rrx.try_recv() {
                            Ok(r) => break r,
                            Err(mpsc::TryRecvError::Empty) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(20))
                                    .await;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        }
                    };
                    let _ = weak.update(cx, |this, cx| {
                        if this.saving
                            || !this.last_initialized
                            || this.selected_profile != target_profile
                            || this.last_factory_fingerprint != start_fp
                        {
                            if this.last_initialized && is_editable_profile(&this.selected_profile)
                            {
                                this.curve_save_status = Some((
                                    true,
                                    "Import aborted: profile state or Factory Default curve changed."
                                        .to_string(),
                                ));
                            }
                            cx.notify();
                            return;
                        }
                        match import_res {
                            Ok(new_draft) => {
                                this.draft = Some(new_draft);
                                this.dragging_point = None;
                                this.selected_point_idx = 0;
                                this.curve_save_status = Some((
                                    false,
                                    "Imported into draft. Review and click Save to apply."
                                        .to_string(),
                                ));
                            }
                            Err(err) => {
                                this.curve_save_status =
                                    Some((true, format!("Import failed: {err}")));
                            }
                        }
                        cx.notify();
                    });
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    let _ = weak.update(cx, |this, cx| {
                        this.curve_save_status =
                            Some((true, format!("Import dialog failed: {err}")));
                        cx.notify();
                    });
                }
                Err(_) => {}
            }
        })
        .detach();
    }

    fn save_draft(&mut self, cx: &mut Context<Self>) {
        if self.saving || !is_editable_profile(&self.selected_profile) {
            return;
        }
        let Some(draft) = &self.draft else {
            return;
        };
        if draft.has_any_violation() {
            self.curve_save_status = Some((
                true,
                "Fix highlighted curve validation errors before saving.".to_string(),
            ));
            cx.notify();
            return;
        }

        let status = self.app.read(cx).status.clone();
        let curves = match draft.to_pwm_curves(&status) {
            Ok(c) => c,
            Err(err) => {
                self.curve_save_status = Some((true, format!("Validation failed: {err}")));
                cx.notify();
                return;
            }
        };

        let payload = match serde_json::to_vec(&curves) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.curve_save_status = Some((true, format!("Failed to serialize curve: {err}")));
                cx.notify();
                return;
            }
        };

        let profile = self.selected_profile.clone();
        let display = profile_display_name(&profile);
        self.saving = true;
        self.dragging_point = None;
        self.curve_save_status = Some((false, format!("Saving {display} curve…")));
        cx.notify();

        let profile_for_thread = profile.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result =
                run_privileged_cmd_with_stdin(&["save-profile", &profile_for_thread], &payload);
            let _ = tx.send(result);
        });

        let app_entity = self.app.clone();
        cx.spawn(async move |weak, cx| {
            let result = loop {
                match rx.try_recv() {
                    Ok(r) => break r,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(stdout) => match format_save_profile_feedback(display, &stdout) {
                        Ok(msg) => {
                            this.curve_save_status = Some((false, msg));
                            app_entity.update(cx, |app, cx| {
                                app.refresh_status(cx);
                            });
                        }
                        Err(msg) => {
                            this.curve_save_status = Some((true, msg));
                            app_entity.update(cx, |app, cx| {
                                app.refresh_logs(cx);
                            });
                        }
                    },
                    Err(err) => {
                        this.curve_save_status =
                            Some((true, format_command_error("Save failed", &err)));
                        app_entity.update(cx, |app, cx| {
                            app.refresh_logs(cx);
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_canvas_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        points: &[(i32, i32)],
        editable: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(plot) = self.last_plot_rect.get() else {
            return;
        };
        let mx: f32 = event.position.x.into();
        let my: f32 = event.position.y.into();
        if let Some(idx) = hit_test_point(plot, points, mx, my) {
            self.selected_point_idx = idx;
            if editable && !self.saving {
                self.dragging_point = Some(idx);
            }
            cx.notify();
        }
    }

    fn handle_canvas_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(idx) = self.dragging_point else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left)
            || self.saving
            || !is_editable_profile(&self.selected_profile)
        {
            self.dragging_point = None;
            cx.notify();
            return;
        }
        let Some(plot) = self.last_plot_rect.get() else {
            return;
        };
        let mx: f32 = event.position.x.into();
        let my: f32 = event.position.y.into();
        let (target_t, target_p) = plot_to_data(plot, mx, my);
        let changed = self.draft.as_mut().is_some_and(|draft| {
            draft.set_point_clamped(&self.selected_channel, idx, target_t, target_p)
        });
        if changed {
            self.curve_save_status = None;
            cx.notify();
        }
    }

    fn stop_dragging(&mut self, cx: &mut Context<Self>) {
        if self.dragging_point.take().is_some() {
            cx.notify();
        }
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = [
            (SettingsTab::General, "tab-general", "General"),
            (SettingsTab::FanCurves, "tab-fan-curves", "Fan Curves"),
        ];
        let mut bar = div()
            .flex()
            .items_center()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE));
        for (tab, id, label) in tabs {
            let active = self.active_tab == tab;
            bar = bar.child(
                div()
                    .id(id)
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .bg(rgb(if active { BG_BTN_PRIMARY } else { BG_CARD }))
                    .border_1()
                    .border_color(rgb(if active {
                        BG_BTN_PRIMARY
                    } else {
                        BORDER_SUBTLE
                    }))
                    .text_color(rgb(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }))
                    .cursor_pointer()
                    .when(!active, |el| el.hover(|s| s.bg(rgb(BG_HOVER))))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
                    .child(label),
            );
        }
        bar
    }

    fn render_general_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let current_secs = app
            .poll_interval_secs
            .load(Ordering::Relaxed)
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        let settings_path_text = app
            .settings_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(unavailable)".to_string());
        let events_log_path_text = app.events_log_path.display().to_string();
        let tray_available = app.tray_available();
        let minimize_to_tray = app.minimize_to_tray;
        let start_minimized = app.start_minimized;

        let (svc_label, svc_fg, svc_bg, svc_border) = service_state_badge(self.watch_service_state);
        let (tray_label, tray_fg, tray_bg, tray_border) = tray_host_badge(tray_available);
        let can_dec = current_secs > MIN_POLL_INTERVAL_SECS;
        let can_inc = current_secs < MAX_POLL_INTERVAL_SECS;

        let mut presets = div().flex().items_center().gap_2();
        for preset in POLL_PRESETS {
            let selected = current_secs == preset;
            presets = presets.child(
                div()
                    .id(format!("poll-preset-{preset}s"))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if selected {
                        BG_BTN_PRIMARY
                    } else {
                        BORDER_SUBTLE
                    }))
                    .bg(rgb(if selected { BG_BTN_PRIMARY } else { BG_MENU }))
                    .text_xs()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(TEXT_PRIMARY))
                    .cursor_pointer()
                    .when(!selected, |el| el.hover(|s| s.bg(rgb(BG_HOVER))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_poll_interval(preset, cx);
                    }))
                    .child(format!("{preset}s")),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Telemetry Polling Interval"),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT_SECONDARY)).child(
                        "Controls how often the main window refreshes temperatures, RPMs, and \
                         event alerts. Changes take effect immediately without restarting.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Quick presets:"),
                            )
                            .child(presets),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                                "Fine-tune ({MIN_POLL_INTERVAL_SECS}–{MAX_POLL_INTERVAL_SECS}s):"
                            )))
                            .child(stepper_button("btn-poll-dec", "−", can_dec).when(
                                can_dec,
                                |el| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        let next = current_secs.saturating_sub(1);
                                        this.apply_poll_interval(next, cx);
                                    }))
                                },
                            ))
                            .child(
                                div()
                                    .min_w(px(44.0))
                                    .flex()
                                    .justify_center()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(format!("{current_secs}s")),
                            )
                            .child(stepper_button("btn-poll-inc", "+", can_inc).when(
                                can_inc,
                                |el| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        let next = current_secs.saturating_add(1);
                                        this.apply_poll_interval(next, cx);
                                    }))
                                },
                            )),
                    )
                    .when_some(self.poll_save_status.as_ref(), |el, (is_err, msg)| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(if *is_err { TEXT_ERROR } else { TEXT_SUCCESS }))
                                .child(msg.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Background Watcher Service (read-only)"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child("asus-fan-watch.service"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(rgb(svc_border))
                                    .bg(rgb(svc_bg))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(svc_fg))
                                    .child(svc_label),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("System Tray & Startup"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child("System tray host"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(rgb(tray_border))
                                    .bg(rgb(tray_bg))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(tray_fg))
                                    .child(tray_label),
                            ),
                    )
                    .child(
                        tray_toggle_row(
                            "toggle-minimize-to-tray",
                            "Minimize to system tray when closing",
                            "Keep running in the tray when the main window closes (if tray host is connected).",
                            minimize_to_tray,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_minimize_to_tray(cx);
                        })),
                    )
                    .child(
                        tray_toggle_row(
                            "toggle-start-minimized",
                            "Start minimized in system tray on login",
                            "Create an XDG autostart entry launching asusfangui --minimized.",
                            start_minimized,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_start_minimized(cx);
                        })),
                    )
                    .when_some(self.tray_save_status.as_ref(), |el, (is_err, msg)| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(if *is_err { TEXT_ERROR } else { TEXT_SUCCESS }))
                                .child(msg.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("File Locations (read-only)"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("GUI settings:"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child(settings_path_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Backend event log:"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child(events_log_path_text),
                            ),
                    ),
            )
    }

    fn render_profile_pills(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex().flex_wrap().gap_1();
        for (id, label) in PROFILE_PILLS {
            let selected = self.selected_profile == id;
            let enabled = !self.saving;
            row = row.child(
                div()
                    .id(format!("profile-pill-{id}"))
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if selected {
                        BG_BTN_PRIMARY
                    } else {
                        BORDER_SUBTLE
                    }))
                    .bg(rgb(if selected { BG_BTN_PRIMARY } else { BG_CARD }))
                    .text_xs()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if selected {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    }))
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .when(!selected, |e| e.hover(|s| s.bg(rgb(BG_HOVER))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_profile(id, cx);
                            }))
                    })
                    .when(!enabled, |el| el.opacity(0.6))
                    .child(label),
            );
        }
        row
    }

    fn render_channel_row(
        &self,
        channels: &[String],
        show_import_export: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut tabs = div().flex().items_center().gap_1();
        for ch in channels {
            let selected = self.selected_channel == *ch;
            let ch_owned = ch.clone();
            tabs = tabs.child(
                div()
                    .id(format!("channel-tab-{ch}"))
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if selected { TEXT_ACCENT } else { BORDER_SUBTLE }))
                    .bg(rgb(if selected { BG_MENU } else { BG_ROOT }))
                    .text_xs()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if selected { TEXT_PRIMARY } else { TEXT_MUTED }))
                    .cursor_pointer()
                    .when(!selected, |el| el.hover(|s| s.bg(rgb(BG_HOVER))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_channel(&ch_owned, cx);
                    }))
                    .child(channel_header(ch)),
            );
        }

        let mut row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(tabs);
        if show_import_export {
            let can_io = !self.saving && self.draft.is_some();
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button_secondary("btn-import-profile", "Import…", can_io)
                            .when(can_io, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| this.import_profile(cx)))
                            }),
                    )
                    .child(
                        button_secondary("btn-export-profile", "Export…", can_io)
                            .when(can_io, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| this.export_profile(cx)))
                            }),
                    ),
            );
        }
        row
    }

    fn render_curve_canvas_card(
        &self,
        points: Vec<(i32, i32)>,
        factory_pwm: Option<Vec<(i32, i32)>>,
        violating_indices: Vec<usize>,
        editable: bool,
        is_factory: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let profile_label = profile_display_name(&self.selected_profile);
        let selected_idx = self.selected_point_idx.min(points.len().saturating_sub(1));
        let dragging_idx = self.dragging_point;

        let plot_cell = Rc::clone(&self.last_plot_rect);
        let points_for_paint = points.clone();
        let points_for_hit = points.clone();
        let factory_for_paint = factory_pwm.clone();

        let swatch_color = if is_factory { TEXT_MUTED } else { TEXT_ACCENT };
        let legend = div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .pt_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .w(px(14.0))
                                    .h(px(2.5))
                                    .rounded_sm()
                                    .bg(rgb(swatch_color)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child(profile_label),
                            ),
                    )
                    .when(!is_factory, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(8.0))
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(rgb(TEXT_ERROR))
                                        .bg(rgba(COLOR_FORBIDDEN_FILL)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child("Factory Default (min floor)"),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(if editable {
                        "Drag handles or use controls below"
                    } else {
                        "Click handle to inspect"
                    }),
            );

        let canvas_el = canvas(
            move |el_bounds, _, _| {
                let ox: f32 = el_bounds.origin.x.into();
                let oy: f32 = el_bounds.origin.y.into();
                let w: f32 = el_bounds.size.width.into();
                let h: f32 = el_bounds.size.height.into();
                let plot = compute_plot_rect(ox, oy, w, h);
                plot_cell.set(Some(plot));
                plot
            },
            move |_el_bounds, plot, window, cx| {
                // Plot backdrop
                window.paint_quad(quad(
                    bounds(point(px(plot.x), px(plot.y)), size(px(plot.w), px(plot.h))),
                    Corners::all(px(2.0)),
                    rgb(BG_CARD_ALT),
                    Edges::all(px(1.0)),
                    rgb(BORDER_SUBTLE),
                    BorderStyle::Solid,
                ));

                let label_color: Hsla = rgb(TEXT_MUTED).into();

                // Horizontal gridlines + Y labels (0%..100%)
                for pct in Y_GRID_TICKS {
                    let (_, gy) = data_to_plot(plot, TEMP_MIN, pct as f32);
                    if pct > 0 && pct < 100 {
                        window.paint_quad(gpui::fill(
                            bounds(point(px(plot.x), px(gy)), size(px(plot.w), px(1.0))),
                            rgba(COLOR_GRIDLINE),
                        ));
                    }
                    paint_axis_label(
                        window,
                        cx,
                        format!("{pct}%"),
                        (plot.x - PLOT_PAD_LEFT, gy - 6.0),
                        TextAlign::Right,
                        PLOT_PAD_LEFT - 6.0,
                        label_color,
                    );
                }

                // Vertical gridlines + X labels (0°C..100°C)
                for temp in X_GRID_TICKS {
                    let (gx, _) = data_to_plot(plot, temp as f32, 0.0);
                    if temp > 0 {
                        window.paint_quad(gpui::fill(
                            bounds(point(px(gx), px(plot.y)), size(px(1.0), px(plot.h))),
                            rgba(COLOR_GRIDLINE),
                        ));
                    }
                    paint_axis_label(
                        window,
                        cx,
                        format!("{temp}°C"),
                        (gx - 18.0, plot.y + plot.h + 6.0),
                        TextAlign::Center,
                        36.0,
                        label_color,
                    );
                }

                // Forbidden floor polygon & dashed Factory Default reference line
                if !is_factory {
                    if let Some(factory) = &factory_for_paint {
                        let poly = forbidden_floor_polygon(plot, factory);
                        if let Some(path) = build_fill_polygon(&poly) {
                            window.paint_path(path, rgba(COLOR_FORBIDDEN_FILL));
                        }
                        let ref_line = factory_reference_polyline(plot, factory);
                        if let Some(path) = build_stroke_polyline(&ref_line, 1.5, Some(&[5.0, 4.0]))
                        {
                            window.paint_path(path, rgba(COLOR_FACTORY_DASH));
                        }
                    }
                }

                // Active curve translucent fill + stroke
                if !points_for_paint.is_empty() {
                    let curve_px: Vec<(f32, f32)> = points_for_paint
                        .iter()
                        .map(|&(t, p)| data_to_plot(plot, t as f32, p as f32))
                        .collect();

                    if curve_px.len() >= 2 {
                        let mut fill_poly = Vec::with_capacity(curve_px.len() + 2);
                        fill_poly.push((curve_px[0].0, plot.y + plot.h));
                        fill_poly.extend_from_slice(&curve_px);
                        fill_poly.push((curve_px[curve_px.len() - 1].0, plot.y + plot.h));
                        if let Some(fill_path) = build_fill_polygon(&fill_poly) {
                            let fill_color = if is_factory {
                                COLOR_FACTORY_FILL
                            } else {
                                COLOR_ACTIVE_FILL
                            };
                            window.paint_path(fill_path, rgba(fill_color));
                        }
                        if let Some(stroke_path) = build_stroke_polyline(&curve_px, 2.5, None) {
                            let stroke_color = if is_factory { TEXT_MUTED } else { TEXT_ACCENT };
                            window.paint_path(stroke_path, rgb(stroke_color));
                        }
                    }

                    // Crosshair through selected point
                    if let Some(&(sx, sy)) = curve_px.get(selected_idx) {
                        let ch_color = if is_factory {
                            COLOR_CROSSHAIR_FACTORY
                        } else {
                            COLOR_CROSSHAIR_ACTIVE
                        };
                        window.paint_quad(gpui::fill(
                            bounds(point(px(sx), px(plot.y)), size(px(1.0), px(plot.h))),
                            rgba(ch_color),
                        ));
                        window.paint_quad(gpui::fill(
                            bounds(point(px(plot.x), px(sy)), size(px(plot.w), px(1.0))),
                            rgba(ch_color),
                        ));
                    }

                    // Circular handles
                    for (idx, &(hx, hy)) in curve_px.iter().enumerate() {
                        let is_selected = idx == selected_idx;
                        let is_dragging = dragging_idx == Some(idx);
                        let is_bad = violating_indices.contains(&idx);
                        let diameter = if is_selected || is_dragging {
                            14.0
                        } else {
                            10.0
                        };
                        let radius = diameter / 2.0;
                        let fill_hex = if is_bad {
                            TEXT_ERROR
                        } else if is_factory {
                            TEXT_MUTED
                        } else if is_selected || is_dragging {
                            TEXT_ACCENT
                        } else {
                            BG_BTN_PRIMARY
                        };
                        let border_hex = if is_selected || is_dragging {
                            TEXT_PRIMARY
                        } else {
                            BG_ROOT
                        };
                        let border_w = if is_selected || is_dragging { 2.0 } else { 1.5 };
                        window.paint_quad(quad(
                            bounds(
                                point(px(hx - radius), px(hy - radius)),
                                size(px(diameter), px(diameter)),
                            ),
                            Corners::all(px(radius)),
                            rgb(fill_hex),
                            Edges::all(px(border_w)),
                            rgb(border_hex),
                            BorderStyle::Solid,
                        ));
                    }
                }
            },
        )
        .w_full()
        .h(px(CANVAS_HEIGHT_PX));

        div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .overflow_hidden()
            .child(legend)
            .child(
                div()
                    .id("curve-canvas-surface")
                    .w_full()
                    .h(px(CANVAS_HEIGHT_PX))
                    .when(editable, |el| el.cursor_pointer())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event, _, cx| {
                            this.handle_canvas_mouse_down(event, &points_for_hit, editable, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.stop_dragging(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.stop_dragging(cx)),
                    )
                    .child(canvas_el),
            )
    }

    fn render_readonly_curve_view(
        &self,
        status: &StatusPayload,
        channel: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let raw_points = status
            .curves
            .as_ref()
            .and_then(|c| c.get(&self.selected_profile))
            .and_then(|m| m.get(channel));

        let Some(pts) = raw_points.filter(|p| !p.is_empty()) else {
            return div()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_CARD))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child("No curve data available for this profile and channel.")
                .into_any_element();
        };

        let is_factory = self.selected_profile == "factory";
        let factory_pwm = if is_factory {
            None
        } else {
            status
                .curves
                .as_ref()
                .and_then(|c| c.get("factory"))
                .and_then(|m| m.get(channel))
                .map(|v| v.iter().map(|pt| (pt.temp_c, pt.pwm)).collect())
        };

        let points_data: Vec<(i32, i32)> = pts.iter().map(|pt| (pt.temp_c, pt.pct)).collect();
        let total = pts.len();
        let idx = self.selected_point_idx.min(total - 1);
        let cur = &pts[idx];
        let can_prev = idx > 0;
        let can_next = idx + 1 < total;

        let fine_tune_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        stepper_button("btn-pt-prev", "‹ Prev", can_prev).when(can_prev, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.select_point_offset(-1, total, cx);
                            }))
                        }),
                    )
                    .child(
                        div()
                            .min_w(px(42.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("Pt #{}", idx + 1)),
                    )
                    .child(stepper_button("btn-pt-next", "Next ›", can_next).when(
                        can_next,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.select_point_offset(1, total, cx);
                            }))
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(format!("Temp: {}°C", cur.temp_c)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("Speed: {}%", cur.pct)),
                    )
                    .child(
                        div()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!("PWM: {}", cur.pwm)),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.render_curve_canvas_card(
                points_data,
                factory_pwm,
                Vec::new(),
                false,
                is_factory,
                cx,
            ))
            .child(fine_tune_bar)
            .into_any_element()
    }

    fn render_editable_curve_editor(
        &self,
        channel: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(draft) = &self.draft else {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_CARD))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child("Curve data is unavailable for editing.")
                .into_any_element();
        };

        let Some(pts) = draft.points(channel) else {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_CARD))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(format!("No editable points for {channel}."))
                .into_any_element();
        };
        if pts.is_empty() {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_CARD))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(format!("No editable points for {channel}."))
                .into_any_element();
        }

        let points_data = pts.to_vec();
        let factory_pwm = draft.factory_points(channel).map(|s| s.to_vec());
        let mut violating_indices = Vec::new();
        let mut first_violation: Option<(usize, String)> = None;
        for i in 0..pts.len() {
            if let Some(msg) = draft.row_violation(channel, i) {
                violating_indices.push(i);
                if first_violation.is_none() {
                    first_violation = Some((i, msg));
                }
            }
        }

        let total = pts.len();
        let idx = self.selected_point_idx.min(total - 1);
        let (temp_c, pct) = pts[idx];
        let floor_pct = draft.factory_floor_pct(channel, idx).unwrap_or(0);
        let selected_err = violating_indices.contains(&idx);
        let can_edit = !self.saving;
        let can_prev = idx > 0;
        let can_next = idx + 1 < total;

        let fine_tune_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2p5()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(if selected_err {
                BORDER_ERROR
            } else {
                BORDER_SUBTLE
            }))
            .bg(rgb(if selected_err { BG_ERROR_ROW } else { BG_CARD }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        stepper_button("btn-pt-prev", "‹ Prev", can_prev).when(can_prev, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.select_point_offset(-1, total, cx);
                            }))
                        }),
                    )
                    .child(
                        div()
                            .min_w(px(38.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("Pt #{}", idx + 1)),
                    )
                    .child(stepper_button("btn-pt-next", "Next ›", can_next).when(
                        can_next,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.select_point_offset(1, total, cx);
                            }))
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        stepper_button("btn-temp-dec", "−", can_edit).when(can_edit, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_temp(idx, -1, cx);
                            }))
                        }),
                    )
                    .child(
                        div()
                            .min_w(px(36.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("{temp_c}°C")),
                    )
                    .child(
                        stepper_button("btn-temp-inc", "+", can_edit).when(can_edit, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_temp(idx, 1, cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        stepper_button("btn-pct-m5", "-5", can_edit).when(can_edit, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, -5, cx);
                            }))
                        }),
                    )
                    .child(
                        stepper_button("btn-pct-m1", "-1", can_edit).when(can_edit, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, -1, cx);
                            }))
                        }),
                    )
                    .child(
                        div()
                            .min_w(px(36.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if selected_err {
                                TEXT_ERROR
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(format!("{pct}%")),
                    )
                    .child(
                        stepper_button("btn-pct-p1", "+1", can_edit).when(can_edit, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, 1, cx);
                            }))
                        }),
                    )
                    .child(
                        stepper_button("btn-pct-p5", "+5", can_edit).when(can_edit, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, 5, cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if selected_err { TEXT_ERROR } else { TEXT_MUTED }))
                    .child(format!("Floor ≥ {floor_pct}%")),
            );

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.render_curve_canvas_card(
                points_data,
                factory_pwm,
                violating_indices,
                true,
                false,
                cx,
            ))
            .child(fine_tune_bar)
            .when_some(first_violation, |el, (v_idx, msg)| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_ERROR))
                        .child(format!("Pt #{}: {msg}", v_idx + 1)),
                )
            })
            .when_some(self.curve_save_status.as_ref(), |el, (is_err, msg)| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(if *is_err { TEXT_ERROR } else { TEXT_SUCCESS }))
                        .child(msg.clone()),
                )
            })
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let initialized = self.app.read(cx).status.initialized;
        let show_editor_actions = self.active_tab == SettingsTab::FanCurves
            && initialized
            && is_editable_profile(&self.selected_profile);

        let close_btn = button_secondary("btn-settings-close", "Close", true).on_click(
            cx.listener(|_, _, window, _| {
                window.remove_window();
            }),
        );

        let mut bar = div()
            .flex()
            .items_center()
            .pt_3()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE));

        if show_editor_actions {
            let has_violation = self
                .draft
                .as_ref()
                .is_none_or(CurveEditorDraft::has_any_violation);
            let can_edit = !self.saving && self.draft.is_some();
            let can_save = !self.saving && self.draft.is_some() && !has_violation;
            let reset_label: &'static str = if self.selected_profile == "user2" {
                "Reset to Performance"
            } else {
                "Reset to Balanced"
            };
            let save_label: &'static str = if self.selected_profile == "user2" {
                "Save User 2"
            } else {
                "Save User 1"
            };

            bar = bar
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            button_secondary("btn-reset-draft", reset_label, can_edit).when(
                                can_edit,
                                |el| {
                                    el.on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_draft_to_seed(cx);
                                    }))
                                },
                            ),
                        )
                        .child(
                            button_secondary("btn-discard-draft", "Discard", can_edit).when(
                                can_edit,
                                |el| {
                                    el.on_click(
                                        cx.listener(|this, _, _, cx| this.discard_draft(cx)),
                                    )
                                },
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            button_primary("btn-save-draft", save_label, can_save)
                                .when(can_save, |el| {
                                    el.on_click(cx.listener(|this, _, _, cx| this.save_draft(cx)))
                                }),
                        )
                        .child(close_btn),
                );
        } else {
            bar = bar.justify_end().child(close_btn);
        }

        bar
    }

    fn render_fan_curves_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.app.read(cx).status.clone();
        if !status.initialized {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_CARD))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Fan Profiles Not Initialized"),
                )
                .child(div().text_xs().text_color(rgb(TEXT_SECONDARY)).child(
                    "Run 'Setup Fan Profiles' in the main window first to capture Factory Default \
                     curves and unlock profile previews and User 1 / User 2 editing.",
                ));
        }

        let channels: Vec<String> = if let Some(draft) = &self.draft {
            draft.channels().to_vec()
        } else if !status.channels.is_empty() {
            status.channels.clone()
        } else {
            status
                .curves
                .as_ref()
                .and_then(|c| c.get(&self.selected_profile))
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default()
        };

        let active_channel = if channels.contains(&self.selected_channel) {
            self.selected_channel.clone()
        } else {
            channels
                .first()
                .cloned()
                .unwrap_or_else(|| "pwm1".to_string())
        };

        let is_editable = is_editable_profile(&self.selected_profile);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.render_profile_pills(cx))
            .when(!channels.is_empty() || is_editable, |el| {
                el.child(self.render_channel_row(&channels, is_editable, cx))
            })
            .child(if is_editable {
                self.render_editable_curve_editor(&active_channel, cx)
                    .into_any_element()
            } else {
                self.render_readonly_curve_view(&status, &active_channel, cx)
                    .into_any_element()
            })
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| {
                window.remove_window();
            }))
            .on_mouse_move(cx.listener(|this, event, _, cx| {
                this.handle_canvas_mouse_move(event, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG_ROOT))
            .text_color(rgb(TEXT_PRIMARY))
            .p_4()
            .gap_3()
            .child(self.render_tabs(cx))
            .child(
                div()
                    .id("settings-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(match self.active_tab {
                        SettingsTab::General => self.render_general_tab(cx).into_any_element(),
                        SettingsTab::FanCurves => self.render_fan_curves_tab(cx).into_any_element(),
                    }),
            )
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_store::load_settings;
    use std::sync::atomic::AtomicU64;

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "asusfangui_settings_view_{prefix}_{}_{}",
                std::process::id(),
                id
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn tray_host_badge_reflects_connection_state() {
        assert_eq!(
            tray_host_badge(true),
            ("Connected", TEXT_SUCCESS, BG_MENU, BORDER_SUBTLE)
        );
        assert_eq!(
            tray_host_badge(false),
            ("Unavailable", TEXT_WARN, BG_WARN_BOX, BORDER_WARN)
        );
    }

    #[test]
    fn build_poll_interval_settings_preserves_tray_preferences() {
        let updated = build_poll_interval_settings(100, false, true);
        assert_eq!(updated.version, 1);
        assert_eq!(updated.poll_interval_secs, MAX_POLL_INTERVAL_SECS);
        assert!(!updated.minimize_to_tray);
        assert!(updated.start_minimized);

        let clamped_low = build_poll_interval_settings(0, true, false);
        assert_eq!(clamped_low.poll_interval_secs, MIN_POLL_INTERVAL_SECS);
        assert!(clamped_low.minimize_to_tray);
        assert!(!clamped_low.start_minimized);
    }

    #[test]
    fn persist_minimize_to_tray_preserves_other_settings_and_reports_missing_path() {
        let tmp = TempDir::new("min_tray");
        let settings_path = tmp.path.join("settings.json");

        let initial = GuiSettings {
            version: 1,
            poll_interval_secs: 5,
            minimize_to_tray: true,
            start_minimized: true,
            theme: ThemeMode::default(),
        };
        save_settings(&settings_path, &initial).expect("save initial settings");

        let updated = GuiSettings {
            minimize_to_tray: false,
            ..initial
        };
        let (is_err, msg) = persist_minimize_to_tray(Some(&settings_path), &updated);
        assert!(!is_err, "unexpected error: {msg}");

        let reloaded = load_settings(&settings_path);
        assert_eq!(reloaded.poll_interval_secs, 5);
        assert!(!reloaded.minimize_to_tray);
        assert!(reloaded.start_minimized);

        let (missing_err, _) = persist_minimize_to_tray(None, &updated);
        assert!(missing_err);
    }

    #[test]
    fn persist_start_minimized_saves_settings_and_syncs_autostart_file() {
        let tmp = TempDir::new("autostart");
        let settings_path = tmp.path.join("settings.json");
        let autostart_path = tmp.path.join("autostart/asusfangui.desktop");
        let exec_path = tmp.path.join("bin/asusfangui");
        let icon_path = tmp.path.join("icons/asusfangui.png");

        let enabled_settings = GuiSettings {
            version: 1,
            poll_interval_secs: 10,
            minimize_to_tray: false,
            start_minimized: true,
            theme: ThemeMode::default(),
        };
        let (is_err, msg) = persist_start_minimized(
            Some(&settings_path),
            &enabled_settings,
            Some(&autostart_path),
            Some(&exec_path),
            Some(&icon_path),
        );
        assert!(!is_err, "unexpected error: {msg}");
        assert!(autostart_path.is_file());
        let desktop = fs::read_to_string(&autostart_path).expect("read desktop file");
        assert!(desktop.contains("--minimized"));
        assert!(desktop.contains(&exec_path.display().to_string()));
        assert!(desktop.contains(&icon_path.display().to_string()));

        let reloaded = load_settings(&settings_path);
        assert_eq!(reloaded.poll_interval_secs, 10);
        assert!(!reloaded.minimize_to_tray);
        assert!(reloaded.start_minimized);

        let disabled_settings = GuiSettings {
            start_minimized: false,
            ..enabled_settings
        };
        let (is_err_off, msg_off) = persist_start_minimized(
            Some(&settings_path),
            &disabled_settings,
            Some(&autostart_path),
            Some(&exec_path),
            Some(&icon_path),
        );
        assert!(!is_err_off, "unexpected error: {msg_off}");
        assert!(!autostart_path.exists());

        let reloaded_off = load_settings(&settings_path);
        assert_eq!(reloaded_off.poll_interval_secs, 10);
        assert!(!reloaded_off.minimize_to_tray);
        assert!(!reloaded_off.start_minimized);

        let (no_auto_err, _) = persist_start_minimized(
            Some(&settings_path),
            &enabled_settings,
            None,
            Some(&exec_path),
            Some(&icon_path),
        );
        assert!(no_auto_err);
        assert!(!load_settings(&settings_path).start_minimized);

        let (no_exec_err, _) = persist_start_minimized(
            Some(&settings_path),
            &enabled_settings,
            Some(&autostart_path),
            None,
            Some(&icon_path),
        );
        assert!(no_exec_err);
        assert!(!load_settings(&settings_path).start_minimized);
    }
}
