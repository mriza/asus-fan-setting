//! Single-instance Logs window displaying recent bounded backend event log entries.

use std::time::Duration;

use asus_fan_core::event_log::{format_timestamp_local, LogLevel};
use gpui::{div, prelude::*, rgb, ClipboardItem, Context, Entity, FocusHandle, FontWeight, Window};

use crate::app::{format_command_error, run_privileged_cmd, FanSwitcherApp};
use crate::backend::{await_blocking_task, spawn_blocking_task};
use crate::logs_model::{can_clear_logs, filter_entries, format_entries_for_copy, LogFilter};
use crate::theme::ThemePalette;
use crate::views::{render_read_only_banner, CloseWindow};
use crate::widgets::{button_danger, button_secondary};

const FILTER_OPTIONS: [(LogFilter, &str, &str); 3] = [
    (LogFilter::All, "filter-all", "All"),
    (
        LogFilter::WarningsAndErrors,
        "filter-alerts",
        "Warnings & Errors",
    ),
    (
        LogFilter::ProfileChanges,
        "filter-changes",
        "Profile Changes",
    ),
];

fn level_badge(level: LogLevel, palette: &ThemePalette) -> (&'static str, u32, u32, u32) {
    match level {
        LogLevel::Info => (
            "INFO",
            palette.text_accent,
            palette.bg_menu,
            palette.border_subtle,
        ),
        LogLevel::Warn => (
            "WARN",
            palette.text_warn,
            palette.bg_warn_box,
            palette.border_warn,
        ),
        LogLevel::Error => (
            "ERROR",
            palette.text_error,
            palette.bg_error_row,
            palette.border_error,
        ),
    }
}

fn empty_state_copy(filter: LogFilter) -> &'static str {
    match filter {
        LogFilter::All => "No backend events recorded yet.",
        LogFilter::WarningsAndErrors => "No warnings or errors recorded.",
        LogFilter::ProfileChanges => "No profile change events recorded yet.",
    }
}

/// GPUI view for inspecting `<state_dir>/events.log` newest-first with filter pills.
pub struct LogsView {
    app: Entity<FanSwitcherApp>,
    focus_handle: FocusHandle,
    filter: LogFilter,
    confirming_clear: bool,
    clearing: bool,
    status_msg: Option<(bool, String)>,
}

impl LogsView {
    pub fn new(
        app: Entity<FanSwitcherApp>,
        initial_filter: LogFilter,
        focus_handle: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        Self {
            app,
            focus_handle,
            filter: initial_filter,
            confirming_clear: false,
            clearing: false,
            status_msg: None,
        }
    }

    pub fn set_filter(&mut self, filter: LogFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.status_msg = None;
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.clearing {
            return;
        }
        self.app.update(cx, |app, cx| {
            app.refresh_logs(cx);
        });
    }

    fn copy_visible(&mut self, cx: &mut Context<Self>) {
        let entries_snapshot = self.app.read(cx).log_entries.clone();
        let filtered = filter_entries(&entries_snapshot, self.filter);
        if filtered.is_empty() {
            return;
        }
        let count = filtered.len();
        let text = format_entries_for_copy(&filtered, format_timestamp_local);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status_msg = Some((
            false,
            format!(
                "Copied {} {} to clipboard.",
                count,
                if count == 1 { "event" } else { "events" }
            ),
        ));
        cx.notify();
    }

    fn request_clear(&mut self, cx: &mut Context<Self>) {
        if !self.app.read(cx).can_control_hardware || self.clearing {
            return;
        }
        self.confirming_clear = true;
        self.status_msg = None;
        cx.notify();
    }

    fn cancel_clear(&mut self, cx: &mut Context<Self>) {
        if self.confirming_clear {
            self.confirming_clear = false;
            cx.notify();
        }
    }

    fn confirm_clear(&mut self, cx: &mut Context<Self>) {
        if !self.app.read(cx).can_control_hardware || self.clearing {
            return;
        }
        self.confirming_clear = false;
        self.clearing = true;
        self.status_msg = Some((false, "Clearing event log…".to_string()));
        cx.notify();

        let rx = spawn_blocking_task("asusfan-clear-logs", || run_privileged_cmd(&["clear-logs"]));
        let app_entity = self.app.clone();
        cx.spawn(async move |weak, cx| {
            let task_result =
                await_blocking_task(rx, cx.background_executor(), Duration::from_millis(30)).await;
            let _ = weak.update(cx, |this, cx| {
                this.clearing = false;
                let cleared = match task_result {
                    Ok(Ok(_)) => {
                        this.status_msg = Some((false, "Event log cleared.".to_string()));
                        true
                    }
                    Ok(Err(err)) => {
                        this.status_msg = Some((true, format_command_error("Clear failed", &err)));
                        false
                    }
                    Err(err) => {
                        this.status_msg = Some((true, format!("Clear failed: {err}")));
                        false
                    }
                };
                app_entity.update(cx, |app, cx| {
                    if cleared {
                        app.notify_host_telemetry_changed();
                    }
                    app.refresh_logs(cx);
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn render_clear_confirm_bar(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border_error))
            .bg(rgb(palette.bg_error_row))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .child("Clear all entries from events.log? This cannot be undone."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button_secondary("btn-logs-clear-cancel", "Cancel", true, palette)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_clear(cx))),
                    )
                    .child(
                        button_danger("btn-logs-clear-confirm", "Clear Logs", palette)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_clear(cx))),
                    ),
            )
    }

    fn render_filter_pills(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
        let bar = div()
            .flex()
            .items_center()
            .justify_between()
            .pb_2()
            .border_b_1()
            .border_color(rgb(palette.border_subtle));

        let mut pills = div().flex().items_center().gap_2();
        for (filter, id, label) in FILTER_OPTIONS {
            let active = self.filter == filter;
            pills = pills.child(
                div()
                    .id(id)
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if active {
                        palette.bg_btn_primary
                    } else {
                        palette.border_subtle
                    }))
                    .bg(rgb(if active {
                        palette.bg_btn_primary
                    } else {
                        palette.bg_card
                    }))
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active {
                        palette.text_on_accent
                    } else {
                        palette.text_secondary
                    }))
                    .cursor_pointer()
                    .when(!active, |el| el.hover(move |s| s.bg(rgb(hover_bg))))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
                    .child(label),
            );
        }

        bar.child(pills)
    }
}

impl Render for LogsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (theme_mode, entries_snapshot, file_len, can_control) = {
            let app = self.app.read(cx);
            (
                app.theme_mode,
                app.log_entries.clone(),
                app.cached_log_stamp.map(|(_, len)| len),
                app.can_control_hardware,
            )
        };
        let palette = ThemePalette::for_mode(theme_mode, window.appearance());
        let filtered = filter_entries(&entries_snapshot, self.filter);
        let can_copy = !filtered.is_empty();
        let can_clear =
            can_control && can_clear_logs(entries_snapshot.is_empty(), file_len, self.clearing);
        let count_text = format!(
            "{} {} shown ({} total)",
            filtered.len(),
            if filtered.len() == 1 {
                "event"
            } else {
                "events"
            },
            entries_snapshot.len()
        );

        let list = if filtered.is_empty() {
            div()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.border_subtle))
                .bg(rgb(palette.bg_card))
                .text_xs()
                .text_color(rgb(palette.text_muted))
                .child(empty_state_copy(self.filter))
        } else {
            let mut rows = div().flex().flex_col().gap_1p5();
            for entry in &filtered {
                let (lvl_text, lvl_fg, lvl_bg, lvl_border) = level_badge(entry.level, &palette);
                let ts = format_timestamp_local(&entry.timestamp);
                rows = rows.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2p5()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(palette.border_subtle))
                        .bg(rgb(palette.bg_card))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(palette.text_muted))
                                        .child(ts),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(rgb(lvl_border))
                                        .bg(rgb(lvl_bg))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(lvl_fg))
                                        .child(lvl_text),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(rgb(palette.bg_menu))
                                        .text_xs()
                                        .text_color(rgb(palette.text_secondary))
                                        .child(entry.source.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(palette.text_primary))
                                        .child(entry.action.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette.text_secondary))
                                .child(entry.message.clone()),
                        ),
                );
            }
            rows
        };

        div()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| {
                window.remove_window();
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(palette.bg_root))
            .text_color(rgb(palette.text_primary))
            .p_4()
            .gap_3()
            .child(self.render_filter_pills(&palette, cx))
            .when(!can_control, |el| {
                el.child(render_read_only_banner(&palette))
            })
            .child(
                div()
                    .id("logs-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .when(self.confirming_clear, |el| {
                el.child(self.render_clear_confirm_bar(&palette, cx))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette.text_muted))
                                    .child(count_text),
                            )
                            .when_some(self.status_msg.as_ref(), |el, (is_err, msg)| {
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
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button_secondary("btn-logs-copy", "Copy", can_copy, &palette).when(
                                    can_copy,
                                    |el| {
                                        el.on_click(
                                            cx.listener(|this, _, _, cx| this.copy_visible(cx)),
                                        )
                                    },
                                ),
                            )
                            .child(
                                button_secondary("btn-logs-clear", "Clear", can_clear, &palette)
                                    .when(can_clear, |el| {
                                        el.on_click(
                                            cx.listener(|this, _, _, cx| this.request_clear(cx)),
                                        )
                                    }),
                            )
                            .child(
                                button_secondary(
                                    "btn-logs-refresh",
                                    "Refresh",
                                    !self.clearing,
                                    &palette,
                                )
                                .when(!self.clearing, |el| {
                                    el.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                                }),
                            )
                            .child(
                                button_secondary("btn-logs-close", "Close", true, &palette)
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.remove_window();
                                    })),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_badge_resolves_distinct_light_and_dark_tokens() {
        let light = ThemePalette::light();
        let dark = ThemePalette::dark();

        assert_eq!(
            level_badge(LogLevel::Info, &light),
            (
                "INFO",
                light.text_accent,
                light.bg_menu,
                light.border_subtle
            )
        );
        assert_eq!(
            level_badge(LogLevel::Warn, &light),
            (
                "WARN",
                light.text_warn,
                light.bg_warn_box,
                light.border_warn
            )
        );
        assert_eq!(
            level_badge(LogLevel::Error, &dark),
            (
                "ERROR",
                dark.text_error,
                dark.bg_error_row,
                dark.border_error
            )
        );
        assert_ne!(
            level_badge(LogLevel::Info, &light).1,
            level_badge(LogLevel::Info, &dark).1
        );
    }
}
