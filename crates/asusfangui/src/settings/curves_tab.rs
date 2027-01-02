//! Fan Curves tab for the Settings window: profile selection, channel tabs,
//! FIFO-safe validated JSON import/export, precision fine-tune bar, and save/reset actions.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use asus_fan_core::controller::StatusPayload;
use asus_fan_core::curves::{
    parse_and_validate_profile_import, ChannelCurves, MAX_IMPORT_FILE_BYTES,
};
use gpui::{div, prelude::*, px, rgb, Context, FontWeight, PathPromptOptions};

use super::{default_seed_for_editable, is_editable_profile, profile_display_name, SettingsView};
use crate::app::{channel_header, format_command_error, run_privileged_cmd_with_stdin};
use crate::backend::{await_blocking_task, spawn_blocking_task};
use crate::curve_editor::{
    factory_curves_fingerprint, format_save_profile_feedback, CurveEditorDraft,
};
use crate::theme::ThemePalette;
use crate::widgets::{button_secondary, stepper_button};

const PROFILE_PILLS: [(&str, &str); 6] = [
    ("factory", "Factory"),
    ("quiet", "Quiet"),
    ("balanced", "Balanced"),
    ("performance", "Performance"),
    ("user1", "User 1 ✎"),
    ("user2", "User 2 ✎"),
];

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

/// Open `path` non-blockingly so FIFOs/named pipes fail immediately instead of hanging,
/// verify it is a regular file, and read at most `MAX_IMPORT_FILE_BYTES` bytes of UTF-8.
pub(crate) fn read_import_file_bounded(path: &Path) -> Result<String, String> {
    // Open with O_NONBLOCK before inspecting metadata so selecting a FIFO never blocks the worker.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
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
    String::from_utf8(bytes).map_err(|_| "File is not valid UTF-8.".to_string())
}

impl SettingsView {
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

    pub(super) fn reset_draft_to_seed(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn discard_draft(&mut self, cx: &mut Context<Self>) {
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
                    let wrx = spawn_blocking_task("asusfan-export-profile", move || {
                        fs::write(&path, &bytes)
                    });
                    let write_res = await_blocking_task(
                        wrx,
                        cx.background_executor(),
                        Duration::from_millis(20),
                    )
                    .await;
                    let _ = weak.update(cx, |this, cx| {
                        match write_res {
                            Ok(Ok(())) => {
                                this.curve_save_status =
                                    Some((false, "Exported profile JSON.".to_string()));
                            }
                            Ok(Err(err)) => {
                                this.curve_save_status =
                                    Some((true, format!("Export failed: {err}")));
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
                    let rrx = spawn_blocking_task("asusfan-import-profile", move || {
                        let content = read_import_file_bounded(&path)?;
                        let exported = parse_and_validate_profile_import(
                            content.as_bytes(),
                            &expected_channels,
                            &factory_curves,
                        )
                        .map_err(|err| err.to_string())?;
                        CurveEditorDraft::from_imported_curves(&exported.curves, &status)
                    });

                    let import_res = await_blocking_task(
                        rrx,
                        cx.background_executor(),
                        Duration::from_millis(20),
                    )
                    .await;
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
                            Ok(Ok(new_draft)) => {
                                this.draft = Some(new_draft);
                                this.dragging_point = None;
                                this.selected_point_idx = 0;
                                this.curve_save_status = Some((
                                    false,
                                    "Imported into draft. Review and click Save to apply."
                                        .to_string(),
                                ));
                            }
                            Ok(Err(err)) => {
                                this.curve_save_status =
                                    Some((true, format!("Import failed: {err}")));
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

    pub(super) fn save_draft(&mut self, cx: &mut Context<Self>) {
        if !self.app.read(cx).can_control_hardware
            || self.saving
            || !is_editable_profile(&self.selected_profile)
        {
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
        let rx = spawn_blocking_task("asusfan-save-profile", move || {
            run_privileged_cmd_with_stdin(&["save-profile", &profile_for_thread], &payload)
        });

        let app_entity = self.app.clone();
        cx.spawn(async move |weak, cx| {
            let task_result =
                await_blocking_task(rx, cx.background_executor(), Duration::from_millis(30)).await;
            let _ = weak.update(cx, |this, cx| {
                this.saving = false;
                match task_result {
                    Ok(Ok(stdout)) => match format_save_profile_feedback(display, &stdout) {
                        Ok(msg) => {
                            this.curve_save_status = Some((false, msg));
                            app_entity.update(cx, |app, cx| {
                                app.notify_host_telemetry_changed();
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
                    Ok(Err(err)) => {
                        this.curve_save_status =
                            Some((true, format_command_error("Save failed", &err)));
                        app_entity.update(cx, |app, cx| {
                            app.refresh_logs(cx);
                        });
                    }
                    Err(err) => {
                        this.curve_save_status = Some((true, format!("Save failed: {err}")));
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

    fn render_profile_pills(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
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
                        palette.bg_btn_primary
                    } else {
                        palette.border_subtle
                    }))
                    .bg(rgb(if selected {
                        palette.bg_btn_primary
                    } else {
                        palette.bg_card
                    }))
                    .text_xs()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if selected {
                        palette.text_on_accent
                    } else {
                        palette.text_secondary
                    }))
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .when(!selected, |e| e.hover(move |s| s.bg(rgb(hover_bg))))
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
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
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
                    .border_color(rgb(if selected {
                        palette.text_accent
                    } else {
                        palette.border_subtle
                    }))
                    .bg(rgb(if selected {
                        palette.bg_menu
                    } else {
                        palette.bg_root
                    }))
                    .text_xs()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if selected {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    }))
                    .cursor_pointer()
                    .when(!selected, |el| el.hover(move |s| s.bg(rgb(hover_bg))))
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
                        button_secondary("btn-import-profile", "Import…", can_io, palette)
                            .when(can_io, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| this.import_profile(cx)))
                            }),
                    )
                    .child(
                        button_secondary("btn-export-profile", "Export…", can_io, palette)
                            .when(can_io, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| this.export_profile(cx)))
                            }),
                    ),
            );
        }
        row
    }

    fn render_readonly_curve_view(
        &self,
        status: &StatusPayload,
        channel: &str,
        palette: &ThemePalette,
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
                .border_color(rgb(palette.border_subtle))
                .bg(rgb(palette.bg_card))
                .text_xs()
                .text_color(rgb(palette.text_muted))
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
            .border_color(rgb(palette.border_subtle))
            .bg(rgb(palette.bg_card))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        stepper_button("btn-pt-prev", "‹ Prev", can_prev, palette).when(
                            can_prev,
                            |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_point_offset(-1, total, cx);
                                }))
                            },
                        ),
                    )
                    .child(
                        div()
                            .min_w(px(42.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child(format!("Pt #{}", idx + 1)),
                    )
                    .child(
                        stepper_button("btn-pt-next", "Next ›", can_next, palette).when(
                            can_next,
                            |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_point_offset(1, total, cx);
                                }))
                            },
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(palette.text_secondary))
                            .child(format!("Temp: {}°C", cur.temp_c)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child(format!("Speed: {}%", cur.pct)),
                    )
                    .child(
                        div()
                            .text_color(rgb(palette.text_muted))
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
                palette,
                cx,
            ))
            .child(fine_tune_bar)
            .into_any_element()
    }

    fn render_editable_curve_editor(
        &self,
        channel: &str,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(draft) = &self.draft else {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.border_subtle))
                .bg(rgb(palette.bg_card))
                .text_xs()
                .text_color(rgb(palette.text_muted))
                .child("Curve data is unavailable for editing.")
                .into_any_element();
        };

        let Some(pts) = draft.points(channel) else {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.border_subtle))
                .bg(rgb(palette.bg_card))
                .text_xs()
                .text_color(rgb(palette.text_muted))
                .child(format!("No editable points for {channel}."))
                .into_any_element();
        };
        if pts.is_empty() {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.border_subtle))
                .bg(rgb(palette.bg_card))
                .text_xs()
                .text_color(rgb(palette.text_muted))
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
                palette.border_error
            } else {
                palette.border_subtle
            }))
            .bg(rgb(if selected_err {
                palette.bg_error_row
            } else {
                palette.bg_card
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        stepper_button("btn-pt-prev", "‹ Prev", can_prev, palette).when(
                            can_prev,
                            |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_point_offset(-1, total, cx);
                                }))
                            },
                        ),
                    )
                    .child(
                        div()
                            .min_w(px(38.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child(format!("Pt #{}", idx + 1)),
                    )
                    .child(
                        stepper_button("btn-pt-next", "Next ›", can_next, palette).when(
                            can_next,
                            |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_point_offset(1, total, cx);
                                }))
                            },
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(stepper_button("btn-temp-dec", "−", can_edit, palette).when(
                        can_edit,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_temp(idx, -1, cx);
                            }))
                        },
                    ))
                    .child(
                        div()
                            .min_w(px(36.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(palette.text_primary))
                            .child(format!("{temp_c}°C")),
                    )
                    .child(stepper_button("btn-temp-inc", "+", can_edit, palette).when(
                        can_edit,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_temp(idx, 1, cx);
                            }))
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(stepper_button("btn-pct-m5", "-5", can_edit, palette).when(
                        can_edit,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, -5, cx);
                            }))
                        },
                    ))
                    .child(stepper_button("btn-pct-m1", "-1", can_edit, palette).when(
                        can_edit,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, -1, cx);
                            }))
                        },
                    ))
                    .child(
                        div()
                            .min_w(px(36.0))
                            .flex()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if selected_err {
                                palette.text_error
                            } else {
                                palette.text_primary
                            }))
                            .child(format!("{pct}%")),
                    )
                    .child(stepper_button("btn-pct-p1", "+1", can_edit, palette).when(
                        can_edit,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, 1, cx);
                            }))
                        },
                    ))
                    .child(stepper_button("btn-pct-p5", "+5", can_edit, palette).when(
                        can_edit,
                        |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.step_pct(idx, 5, cx);
                            }))
                        },
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if selected_err {
                        palette.text_error
                    } else {
                        palette.text_muted
                    }))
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
                palette,
                cx,
            ))
            .child(fine_tune_bar)
            .when_some(first_violation, |el, (v_idx, msg)| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_error))
                        .child(format!("Pt #{}: {msg}", v_idx + 1)),
                )
            })
            .when_some(self.curve_save_status.as_ref(), |el, (is_err, msg)| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(if *is_err {
                            palette.text_error
                        } else {
                            palette.text_success
                        }))
                        .child(msg.clone()),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_fan_curves_tab(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let status = self.app.read(cx).status.clone();
        if !status.initialized {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.border_subtle))
                .bg(rgb(palette.bg_card))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text_primary))
                        .child("Fan Profiles Not Initialized"),
                )
                .child(div().text_xs().text_color(rgb(palette.text_secondary)).child(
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
            .child(self.render_profile_pills(palette, cx))
            .when(!channels.is_empty() || is_editable, |el| {
                el.child(self.render_channel_row(&channels, is_editable, palette, cx))
            })
            .child(if is_editable {
                self.render_editable_curve_editor(&active_channel, palette, cx)
                    .into_any_element()
            } else {
                self.render_readonly_curve_view(&status, &active_channel, palette, cx)
                    .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "asusfangui_settings_curves_{prefix}_{}_{}",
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
    fn read_import_file_bounded_rejects_fifo_without_blocking() {
        let tmp = TempDir::new("fifo");
        let fifo_path = tmp.path.join("profile.fifo");
        let c_path = CString::new(fifo_path.as_os_str().as_bytes()).expect("fifo cstring");
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());

        let err = read_import_file_bounded(&fifo_path).expect_err("FIFO must be rejected");
        assert!(
            err.contains("regular file"),
            "unexpected error for FIFO: {err}"
        );
    }

    #[test]
    fn read_import_file_bounded_reads_regular_file_and_rejects_oversized() {
        let tmp = TempDir::new("regular");
        let ok_path = tmp.path.join("valid.json");
        fs::write(&ok_path, "{\"ok\":true}").expect("write valid file");
        assert_eq!(
            read_import_file_bounded(&ok_path).expect("read regular file"),
            "{\"ok\":true}"
        );

        let huge_path = tmp.path.join("huge.json");
        fs::write(&huge_path, vec![b'a'; MAX_IMPORT_FILE_BYTES + 1]).expect("write oversized file");
        let err = read_import_file_bounded(&huge_path).expect_err("oversized file must fail");
        assert!(
            err.contains("exceeds maximum size"),
            "unexpected error for oversized file: {err}"
        );
    }
}
