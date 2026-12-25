//! Single-instance Settings window (`General` polling interval and `Fan Curves` editor).

use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use asus_fan_core::controller::StatusPayload;
use gpui::{
    div, prelude::*, px, rgb, Context, Entity, FocusHandle, FontWeight, SharedString, Window,
};

use crate::app::{
    channel_header, format_command_error, run_privileged_cmd_with_stdin, FanSwitcherApp,
};
use crate::curve_editor::CurveEditorDraft;
use crate::settings_store::{
    save_settings, GuiSettings, MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS, POLL_PRESETS,
};
use crate::views::{
    button_primary, button_secondary, CloseWindow, BG_BTN_PRIMARY, BG_CARD, BG_CARD_ALT,
    BG_ERROR_ROW, BG_HOVER, BG_MENU, BG_ROOT, BORDER_ERROR, BORDER_SUBTLE, TEXT_ACCENT, TEXT_ERROR,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_SUCCESS,
};

const PROFILE_PILLS: [(&str, &str); 6] = [
    ("factory", "Factory"),
    ("quiet", "Quiet"),
    ("balanced", "Balanced"),
    ("performance", "Performance"),
    ("user1", "User 1 ✎"),
    ("user2", "User 2 ✎"),
];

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

/// GPUI view for the Settings window (`General` and `Fan Curves` tabs).
pub struct SettingsView {
    app: Entity<FanSwitcherApp>,
    focus_handle: FocusHandle,
    active_tab: SettingsTab,
    poll_save_status: Option<(bool, String)>,
    selected_profile: String,
    selected_channel: String,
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
        cx.observe(&app, |_, _, cx| cx.notify()).detach();

        let selected_channel = initial_status
            .channels
            .first()
            .cloned()
            .unwrap_or_else(|| "pwm1".to_string());
        Self {
            app,
            focus_handle,
            active_tab: SettingsTab::General,
            poll_save_status: None,
            selected_profile: "factory".to_string(),
            selected_channel,
            draft: None,
            curve_save_status: None,
            saving: false,
        }
    }

    fn set_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.active_tab != tab {
            self.active_tab = tab;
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
        let settings_path = self.app.update(cx, |app, cx| {
            app.set_poll_interval_secs(secs);
            cx.notify();
            app.settings_path.clone()
        });

        let Some(path) = settings_path else {
            self.poll_save_status = Some((
                true,
                "Updated in memory only (could not resolve settings.json path).".to_string(),
            ));
            cx.notify();
            return;
        };

        let settings = GuiSettings {
            version: 1,
            poll_interval_secs: secs,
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

    fn select_profile(&mut self, profile: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.selected_profile = profile.to_string();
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
        self.curve_save_status = Some((false, "Discarded unsaved edits.".to_string()));
        cx.notify();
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
                    Ok(_) => {
                        this.curve_save_status =
                            Some((false, format!("Saved {display} curve successfully.")));
                        app_entity.update(cx, |app, cx| {
                            app.refresh_status(cx);
                        });
                    }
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

    fn render_channel_tabs(&self, channels: &[String], cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex().items_center().gap_1();
        for ch in channels {
            let selected = self.selected_channel == *ch;
            let ch_owned = ch.clone();
            row = row.child(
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
        row
    }

    fn render_readonly_curve_table(
        &self,
        status: &StatusPayload,
        channel: &str,
    ) -> impl IntoElement {
        let points = status
            .curves
            .as_ref()
            .and_then(|c| c.get(&self.selected_profile))
            .and_then(|m| m.get(channel));

        let mut table = div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .overflow_hidden();

        table = table.child(
            div()
                .flex()
                .w_full()
                .bg(rgb(BG_MENU))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .py_1()
                .px_3()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child("Temp"),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child("Fan Speed"),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_end()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child("Raw PWM"),
                ),
        );

        match points {
            Some(pts) if !pts.is_empty() => {
                for (idx, pt) in pts.iter().enumerate() {
                    table = table.child(
                        div()
                            .flex()
                            .w_full()
                            .px_3()
                            .py_1p5()
                            .bg(rgb(if idx % 2 == 0 { BG_CARD } else { BG_CARD_ALT }))
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(format!("{}°C", pt.temp_c)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .justify_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(format!("{}%", pt.pct)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .justify_end()
                                    .text_xs()
                                    .text_color(rgb(TEXT_SECONDARY))
                                    .child(format!("{}", pt.pwm)),
                            ),
                    );
                }
            }
            _ => {
                table = table.child(
                    div()
                        .p_3()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("No curve data available for this profile and channel."),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                "{} — read-only preview for {}.",
                profile_display_name(&self.selected_profile),
                channel_header(channel)
            )))
            .child(table)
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
                .child("Curve data is unavailable for editing.");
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
                .child(format!("No editable points for {channel}."));
        };

        let can_edit = !self.saving;
        let seed_name = profile_display_name(default_seed_for_editable(&self.selected_profile));
        let profile_label = profile_display_name(&self.selected_profile);

        let mut table = div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .overflow_hidden();

        table = table.child(
            div()
                .flex()
                .items_center()
                .w_full()
                .bg(rgb(BG_MENU))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .px_3()
                .py_1()
                .child(
                    div()
                        .w(px(150.0))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child("Temp (°C)"),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child("Speed (%)"),
                )
                .child(
                    div()
                        .w(px(90.0))
                        .flex()
                        .justify_end()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child("Factory Min"),
                ),
        );

        for (idx, &(temp_c, pct)) in pts.iter().enumerate() {
            let floor_pct = draft.factory_floor_pct(channel, idx).unwrap_or(0);
            let violation = draft.row_violation(channel, idx);
            let is_err = violation.is_some();

            let mut row_wrap = div().flex().flex_col().bg(rgb(if is_err {
                BG_ERROR_ROW
            } else if idx % 2 == 0 {
                BG_CARD
            } else {
                BG_CARD_ALT
            }));
            if is_err {
                row_wrap = row_wrap.border_l_2().border_color(rgb(BORDER_ERROR));
            }

            row_wrap = row_wrap.child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .w(px(150.0))
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                stepper_button(format!("temp-dec-{idx}"), "−", can_edit).when(
                                    can_edit,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_temp(idx, -1, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                div()
                                    .min_w(px(44.0))
                                    .flex()
                                    .justify_center()
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(format!("{temp_c}°C")),
                            )
                            .child(
                                stepper_button(format!("temp-inc-{idx}"), "+", can_edit).when(
                                    can_edit,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_temp(idx, 1, cx);
                                        }))
                                    },
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .child(
                                stepper_button(format!("pct-m5-{idx}"), "-5", can_edit).when(
                                    can_edit,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_pct(idx, -5, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                stepper_button(format!("pct-m1-{idx}"), "-1", can_edit).when(
                                    can_edit,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_pct(idx, -1, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                div()
                                    .min_w(px(44.0))
                                    .flex()
                                    .justify_center()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if is_err { TEXT_ERROR } else { TEXT_PRIMARY }))
                                    .child(format!("{pct}%")),
                            )
                            .child(
                                stepper_button(format!("pct-p1-{idx}"), "+1", can_edit).when(
                                    can_edit,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_pct(idx, 1, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                stepper_button(format!("pct-p5-{idx}"), "+5", can_edit).when(
                                    can_edit,
                                    |el| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_pct(idx, 5, cx);
                                        }))
                                    },
                                ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(90.0))
                            .flex()
                            .justify_end()
                            .text_xs()
                            .text_color(rgb(if is_err { TEXT_ERROR } else { TEXT_MUTED }))
                            .child(format!("≥ {floor_pct}%")),
                    ),
            );

            if let Some(msg) = violation {
                row_wrap = row_wrap.child(
                    div()
                        .px_3()
                        .pb_1()
                        .text_xs()
                        .text_color(rgb(TEXT_ERROR))
                        .child(msg),
                );
            }

            table = table.child(row_wrap);
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                "Editing {profile_label} — points must stay monotonic and at or above \
                     Factory Default. Seeded from {seed_name}."
            )))
            .child(table)
            .when_some(self.curve_save_status.as_ref(), |el, (is_err, msg)| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(if *is_err { TEXT_ERROR } else { TEXT_SUCCESS }))
                        .child(msg.clone()),
                )
            })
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

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.render_profile_pills(cx))
            .when(!channels.is_empty(), |el| {
                el.child(self.render_channel_tabs(&channels, cx))
            })
            .child(if is_editable_profile(&self.selected_profile) {
                self.render_editable_curve_editor(&active_channel, cx)
                    .into_any_element()
            } else {
                self.render_readonly_curve_table(&status, &active_channel)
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
