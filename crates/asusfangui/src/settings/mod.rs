//! Single-instance Settings window (`General` preferences and `Fan Curves` canvas editor).

mod battery_limit;
mod curve_canvas_view;
mod curves_tab;
mod general_tab;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use asus_fan_core::controller::StatusPayload;
use asus_fan_core::watcher::{read_watch_service_state, ServiceState};
use gpui::{div, prelude::*, rgb, Context, Entity, FocusHandle, FontWeight, Window};

use crate::app::FanSwitcherApp;
use crate::backend::{await_blocking_task, spawn_blocking_task};
use crate::curve_canvas::PlotRect;
use crate::curve_editor::{factory_curves_fingerprint, CurveEditorDraft};
use crate::theme::{resolve_theme, ThemePalette};
use crate::views::{render_read_only_banner, CloseWindow};
use crate::widgets::{button_primary, button_secondary};
use battery_limit::{BatteryLimitUiState, SliderTrackRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    General,
    FanCurves,
}

pub(super) fn is_editable_profile(profile: &str) -> bool {
    matches!(profile, "user1" | "user2")
}

pub(super) fn profile_display_name(profile: &str) -> &'static str {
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

pub(super) fn default_seed_for_editable(profile: &str) -> &'static str {
    if profile == "user2" {
        "performance"
    } else {
        "balanced"
    }
}

/// GPUI view for the Settings window (`General` and `Fan Curves` tabs).
pub struct SettingsView {
    pub(super) app: Entity<FanSwitcherApp>,
    focus_handle: FocusHandle,
    active_tab: SettingsTab,
    pub(super) theme_save_status: Option<(bool, String)>,
    pub(super) poll_save_status: Option<(bool, String)>,
    pub(super) tray_save_status: Option<(bool, String)>,
    pub(super) selected_profile: String,
    pub(super) selected_channel: String,
    pub(super) selected_point_idx: usize,
    pub(super) dragging_point: Option<usize>,
    pub(super) last_plot_rect: Rc<Cell<Option<PlotRect>>>,
    battery_limit_state: BatteryLimitUiState,
    pub(super) battery_limit_selected: u8,
    pub(super) battery_limit_applying: bool,
    pub(super) battery_limit_dragging: bool,
    pub(super) battery_limit_feedback: Option<(bool, String)>,
    battery_limit_track_rect: Rc<Cell<Option<SliderTrackRect>>>,
    pub(super) watch_service_state: Option<ServiceState>,
    pub(super) last_curves_revision: u64,
    pub(super) last_initialized: bool,
    pub(super) last_factory_fingerprint: Option<BTreeMap<String, Vec<(i32, i32)>>>,
    pub(super) draft: Option<CurveEditorDraft>,
    pub(super) curve_save_status: Option<(bool, String)>,
    pub(super) saving: bool,
}

impl SettingsView {
    pub fn new(
        app: Entity<FanSwitcherApp>,
        initial_status: StatusPayload,
        focus_handle: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();

        cx.observe(&app, |this, app, cx| {
            let (now_rev, now_initialized) = {
                let app_ref = app.read(cx);
                (app_ref.curves_revision, app_ref.status.initialized)
            };

            if now_rev != this.last_curves_revision || now_initialized != this.last_initialized {
                let status = app.read(cx).status.clone();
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

                this.last_curves_revision = now_rev;
                this.last_initialized = now_initialized;
                this.last_factory_fingerprint = now_fp;
            }

            cx.notify();
        })
        .detach();

        let svc_rx = spawn_blocking_task("asusfan-watch-state", read_watch_service_state);
        cx.spawn(async move |weak, cx| {
            let state =
                await_blocking_task(svc_rx, cx.background_executor(), Duration::from_millis(30))
                    .await
                    .unwrap_or(ServiceState::Unknown);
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
        let last_curves_revision = app.read(cx).curves_revision;
        let last_initialized = initial_status.initialized;
        let last_factory_fingerprint = factory_curves_fingerprint(&initial_status);

        let mut view = Self {
            app,
            focus_handle,
            active_tab: SettingsTab::General,
            theme_save_status: None,
            poll_save_status: None,
            tray_save_status: None,
            selected_profile: "factory".to_string(),
            selected_channel,
            selected_point_idx: 0,
            dragging_point: None,
            last_plot_rect: Rc::new(Cell::new(None)),
            battery_limit_state: BatteryLimitUiState::Loading,
            battery_limit_selected: 100,
            battery_limit_applying: false,
            battery_limit_dragging: false,
            battery_limit_feedback: None,
            battery_limit_track_rect: Rc::new(Cell::new(None)),
            watch_service_state: None,
            last_curves_revision,
            last_initialized,
            last_factory_fingerprint,
            draft: None,
            curve_save_status: None,
            saving: false,
        };
        view.load_battery_limit_status(cx);
        view
    }

    pub(super) fn clamp_selected_point(&mut self) {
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

    pub(super) fn sync_selected_channel_from_app(&mut self, cx: &Context<Self>) {
        let channels = self.app.read(cx).status.channels.clone();
        if !channels.is_empty() && !channels.contains(&self.selected_channel) {
            self.selected_channel = channels[0].clone();
        }
    }

    fn render_tabs(&self, palette: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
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
            .border_color(rgb(palette.border_subtle));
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
                    .bg(rgb(if active {
                        palette.bg_btn_primary
                    } else {
                        palette.bg_card
                    }))
                    .border_1()
                    .border_color(rgb(if active {
                        palette.bg_btn_primary
                    } else {
                        palette.border_subtle
                    }))
                    .text_color(rgb(if active {
                        palette.text_on_accent
                    } else {
                        palette.text_secondary
                    }))
                    .cursor_pointer()
                    .when(!active, |el| el.hover(move |s| s.bg(rgb(hover_bg))))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
                    .child(label),
            );
        }
        bar
    }

    fn render_footer(&self, palette: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let (initialized, can_control) = {
            let app = self.app.read(cx);
            (app.status.initialized, app.can_control_hardware)
        };
        let show_editor_actions = self.active_tab == SettingsTab::FanCurves
            && initialized
            && is_editable_profile(&self.selected_profile);

        let close_btn = button_secondary("btn-settings-close", "Close", true, palette).on_click(
            cx.listener(|_, _, window, _| {
                window.remove_window();
            }),
        );

        let mut bar = div()
            .flex()
            .items_center()
            .pt_3()
            .border_t_1()
            .border_color(rgb(palette.border_subtle));

        if show_editor_actions {
            let has_violation = self
                .draft
                .as_ref()
                .is_none_or(CurveEditorDraft::has_any_violation);
            let can_edit = !self.saving && self.draft.is_some();
            let can_save = can_control && !self.saving && self.draft.is_some() && !has_violation;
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
                            button_secondary("btn-reset-draft", reset_label, can_edit, palette)
                                .when(can_edit, |el| {
                                    el.on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_draft_to_seed(cx);
                                    }))
                                }),
                        )
                        .child(
                            button_secondary("btn-discard-draft", "Discard", can_edit, palette)
                                .when(can_edit, |el| {
                                    el.on_click(
                                        cx.listener(|this, _, _, cx| this.discard_draft(cx)),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            button_primary("btn-save-draft", save_label, can_save, palette)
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
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (theme_mode, can_control) = {
            let app = self.app.read(cx);
            (app.theme_mode, app.can_control_hardware)
        };
        let appearance = window.appearance();
        let resolved = resolve_theme(theme_mode, appearance);
        let palette = ThemePalette::for_mode(theme_mode, appearance);

        div()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| {
                window.remove_window();
            }))
            .on_mouse_move(cx.listener(|this, event, _, cx| {
                this.handle_canvas_mouse_move(event, cx);
                this.handle_battery_slider_mouse_move(event, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(palette.bg_root))
            .text_color(rgb(palette.text_primary))
            .p_4()
            .gap_3()
            .child(self.render_tabs(&palette, cx))
            .child(
                div()
                    .id("settings-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!can_control, |el| {
                        el.child(render_read_only_banner(&palette))
                    })
                    .child(match self.active_tab {
                        SettingsTab::General => self
                            .render_general_tab(&palette, resolved, cx)
                            .into_any_element(),
                        SettingsTab::FanCurves => {
                            self.render_fan_curves_tab(&palette, cx).into_any_element()
                        }
                    }),
            )
            .child(self.render_footer(&palette, cx))
    }
}
