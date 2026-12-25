//! Single-instance Logs window displaying recent bounded backend event log entries.

use asus_fan_core::event_log::LogLevel;
use gpui::{div, prelude::*, rgb, Context, Entity, FocusHandle, FontWeight, Window};

use crate::app::FanSwitcherApp;
use crate::logs_model::{filter_entries, format_timestamp_short, LogFilter};
use crate::views::{
    button_secondary, CloseWindow, BG_BTN_PRIMARY, BG_CARD, BG_ERROR_ROW, BG_HOVER, BG_MENU,
    BG_ROOT, BG_WARN_BOX, BORDER_ERROR, BORDER_SUBTLE, BORDER_WARN, TEXT_ACCENT, TEXT_ERROR,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_WARN,
};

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

fn level_badge(level: LogLevel) -> (&'static str, u32, u32, u32) {
    match level {
        LogLevel::Info => ("INFO", TEXT_ACCENT, BG_MENU, BORDER_SUBTLE),
        LogLevel::Warn => ("WARN", TEXT_WARN, BG_WARN_BOX, BORDER_WARN),
        LogLevel::Error => ("ERROR", TEXT_ERROR, BG_ERROR_ROW, BORDER_ERROR),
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
}

impl LogsView {
    pub fn new(
        app: Entity<FanSwitcherApp>,
        initial_filter: LogFilter,
        focus_handle: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            focus_handle,
            filter: initial_filter,
        }
    }

    pub fn set_filter(&mut self, filter: LogFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.refresh_logs(cx);
        });
    }

    fn render_filter_pills(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div()
            .flex()
            .items_center()
            .justify_between()
            .pb_2()
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE));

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
                        BG_BTN_PRIMARY
                    } else {
                        BORDER_SUBTLE
                    }))
                    .bg(rgb(if active { BG_BTN_PRIMARY } else { BG_CARD }))
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    }))
                    .cursor_pointer()
                    .when(!active, |el| el.hover(|s| s.bg(rgb(BG_HOVER))))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
                    .child(label),
            );
        }

        bar.child(pills)
    }
}

impl Render for LogsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries_snapshot = self.app.read(cx).log_entries.clone();
        let filtered = filter_entries(&entries_snapshot, self.filter);
        let count_text = format!(
            "{} {} shown ({} total)",
            filtered.len(),
            if filtered.len() == 1 { "event" } else { "events" },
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
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_CARD))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(empty_state_copy(self.filter))
        } else {
            let mut rows = div().flex().flex_col().gap_1p5();
            for entry in filtered {
                let (lvl_text, lvl_fg, lvl_bg, lvl_border) = level_badge(entry.level);
                let ts = format_timestamp_short(&entry.timestamp);
                rows = rows.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2p5()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .bg(rgb(BG_CARD))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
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
                                        .bg(rgb(BG_MENU))
                                        .text_xs()
                                        .text_color(rgb(TEXT_SECONDARY))
                                        .child(entry.source.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(entry.action.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_SECONDARY))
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
            .bg(rgb(BG_ROOT))
            .text_color(rgb(TEXT_PRIMARY))
            .p_4()
            .gap_3()
            .child(self.render_filter_pills(cx))
            .child(
                div()
                    .id("logs-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(count_text),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button_secondary("btn-logs-refresh", "Refresh", true)
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            )
                            .child(
                                button_secondary("btn-logs-close", "Close", true).on_click(
                                    cx.listener(|_, _, window, _| {
                                        window.remove_window();
                                    }),
                                ),
                            ),
                    ),
            )
    }
}
