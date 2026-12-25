//! GPUI views for the main switcher window, curve preview table, and confirmation modals.

use asus_fan_core::power_mode::display_power_mode_label;
use asus_fan_core::APP_VERSION;
use gpui::{
    actions, div, img, prelude::*, px, rgb, rgba, Context, FontWeight, ImageSource, MouseButton,
    Window,
};

use crate::app::{build_curve_preview_rows, format_gpu_temp, FanSwitcherApp, MODE_OPTIONS};
use crate::update_modal::{
    truncate_release_notes, UpdateModalState, MAX_RELEASE_NOTES_CHARS, RESTART_WARNING_COPY,
};

actions!(asusfangui, [CloseWindow]);

// Neutral dark slate palette legible across both dark and light desktop environments.
const BG_ROOT: u32 = 0x181a1f;
const BG_CARD: u32 = 0x22262e;
const BG_CARD_ALT: u32 = 0x1d2027;
const BG_MENU: u32 = 0x252a34;
const BG_HOVER: u32 = 0x2e3440;
const BG_BTN_SECONDARY: u32 = 0x2c313c;
const BG_BTN_PRIMARY: u32 = 0x2563eb;
const BG_BTN_PRIMARY_HOVER: u32 = 0x3b82f6;
const BG_BTN_DANGER: u32 = 0xb91c1c;
const BG_BTN_DANGER_HOVER: u32 = 0xdc2626;
const BG_WARN_BOX: u32 = 0x2f2515;
const BORDER_SUBTLE: u32 = 0x323846;
const BORDER_WARN: u32 = 0x92621a;
const TEXT_PRIMARY: u32 = 0xf3f4f6;
const TEXT_SECONDARY: u32 = 0xc5cad3;
const TEXT_MUTED: u32 = 0x8e96a4;
const TEXT_ACCENT: u32 = 0x60a5fa;
const TEXT_WARN: u32 = 0xfbbf24;
const TEXT_SUCCESS: u32 = 0x4ade80;
const TEXT_ERROR: u32 = 0xf87171;
const OVERLAY_SCRIM: u32 = 0x000000b8;

fn format_rpm(value: Option<i32>) -> String {
    match value {
        Some(rpm) => format!("{rpm} RPM"),
        None => "- RPM".to_string(),
    }
}

fn button_primary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let mut el = div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(BG_BTN_PRIMARY))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_PRIMARY))
        .child(label);
    if enabled {
        el = el
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BG_BTN_PRIMARY_HOVER)));
    } else {
        el = el.opacity(0.5);
    }
    el
}

fn button_secondary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let mut el = div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .bg(rgb(BG_BTN_SECONDARY))
        .text_sm()
        .text_color(rgb(TEXT_PRIMARY))
        .child(label);
    if enabled {
        el = el.cursor_pointer().hover(|s| s.bg(rgb(BG_HOVER)));
    } else {
        el = el.opacity(0.5);
    }
    el
}

fn button_danger(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(BG_BTN_DANGER))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_PRIMARY))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(BG_BTN_DANGER_HOVER)))
        .child(label)
}

impl FanSwitcherApp {
    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let initialized = self.status.initialized;
        div()
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .pb_2()
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        img(ImageSource::Image(self.app_icon.clone()))
                            .size(px(22.0))
                            .rounded_sm(),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("ASUS Fan Curve Switcher"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!("v{APP_VERSION}")),
                    ),
            )
            .child(
                div()
                    .id("tools-menu-button")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .text_xs()
                    .text_color(rgb(TEXT_SECONDARY))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_tools_menu(cx)))
                    .child("Tools ▾"),
            )
            .when(self.tools_menu_open, |el| {
                el.child(
                    div()
                        .id("tools-dropdown")
                        .absolute()
                        .right_0()
                        .top(px(34.0))
                        .w(px(210.0))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .bg(rgb(BG_MENU))
                        .shadow_lg()
                        .py_1()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("menu-refresh")
                                .px_3()
                                .py_1()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_click(cx.listener(|this, _, _, cx| this.refresh_status(cx)))
                                .child("Refresh Status"),
                        )
                        .child(
                            div()
                                .id("menu-check-updates")
                                .px_3()
                                .py_1()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_click(cx.listener(|this, _, _, cx| this.open_update_check(cx)))
                                .child("Check for Updates…"),
                        )
                        .child(div().h(px(1.0)).my_1().bg(rgb(BORDER_SUBTLE)))
                        .child({
                            let mut item = div()
                                .id("menu-reset-factory")
                                .px_3()
                                .py_1()
                                .text_xs()
                                .text_color(rgb(if initialized {
                                    TEXT_ERROR
                                } else {
                                    TEXT_MUTED
                                }))
                                .child("Reset to Factory Default");
                            if initialized && !self.busy {
                                item = item
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(BG_HOVER)))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_reset_confirm(cx)),
                                    );
                            } else {
                                item = item.opacity(0.5);
                            }
                            item
                        }),
                )
            })
    }

    fn render_telemetry_card(&self) -> impl IntoElement {
        let hwmon_line = match &self.status.hwmon_path {
            Some(path) => format!("hwmon: {path}"),
            None => format!(
                "hwmon: not detected ({})",
                self.status.hwmon_error.as_deref().unwrap_or("unavailable")
            ),
        };
        let power_mode_line = format!(
            "Power Mode: {} (system, read-only)",
            display_power_mode_label(&self.status.system_power_mode)
        );
        let active_curve_line = format!(
            "Active Curve: {}",
            self.status.effective_profile.as_deref().unwrap_or("-")
        );

        let cpu_temp = match self.status.temperatures.cpu_c {
            Some(t) => format!("{t:.1}°C"),
            None => "N/A".to_string(),
        };
        let cpu_rpm = format_rpm(self.status.fan_rpm.get("cpu").copied().flatten());
        let cpu_line = format!("CPU: {cpu_temp}  |  {cpu_rpm}");

        let gpu_temp = format_gpu_temp(&self.status.temperatures);
        let gpu_rpm = format_rpm(self.status.fan_rpm.get("gpu").copied().flatten());
        let mut gpu_line = format!("GPU: {gpu_temp}  |  {gpu_rpm}");
        if let Some(mid) = self.status.fan_rpm.get("mid").copied().flatten() {
            gpu_line.push_str(&format!("  |  Mid: {mid} RPM"));
        }

        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(hwmon_line))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_SECONDARY))
                    .child(power_mode_line),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(active_curve_line),
            )
            .child(div().h(px(1.0)).my_1().bg(rgb(BORDER_SUBTLE)))
            .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(cpu_line))
            .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(gpu_line))
    }

    fn render_uninitialized_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = !self.busy;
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
                    .text_xs()
                    .text_color(rgb(TEXT_SECONDARY))
                    .child(
                        "Fan profiles are not set up yet. Click 'Setup Fan Profiles' to capture \
                         factory values and generate Quiet, Balanced, and Performance curves.",
                    ),
            )
            .child(
                div().flex().justify_start().child(
                    button_primary("btn-setup", "Setup Fan Profiles", enabled).when(
                        enabled,
                        |el| el.on_click(cx.listener(|this, _, _, cx| this.do_setup(cx))),
                    ),
                ),
            )
    }

    fn render_mode_radios(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut container = div().flex().flex_col().gap_1();
        for (mode_id, label) in MODE_OPTIONS {
            let selected = self.selected_mode == mode_id;
            let row_id = format!("radio-{mode_id}");
            container = container.child(
                div()
                    .id(row_id)
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if selected { BG_CARD } else { BG_ROOT }))
                    .border_1()
                    .border_color(rgb(if selected { BG_BTN_PRIMARY } else { BG_ROOT }))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_mode(mode_id, cx);
                    }))
                    .child(
                        div()
                            .size(px(14.0))
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(if selected {
                                TEXT_ACCENT
                            } else {
                                TEXT_MUTED
                            }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |dot| {
                                dot.child(div().size(px(7.0)).rounded_full().bg(rgb(TEXT_ACCENT)))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if selected {
                                TEXT_PRIMARY
                            } else {
                                TEXT_SECONDARY
                            }))
                            .child(label),
                    ),
            );
        }
        container
    }

    fn render_curve_table(&self) -> impl IntoElement {
        let (title, headers, rows) = build_curve_preview_rows(&self.status, &self.selected_mode);

        let mut table = div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .overflow_hidden();

        if !headers.is_empty() {
            let mut header_row = div()
                .flex()
                .w_full()
                .bg(rgb(BG_MENU))
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE));
            for h in &headers {
                header_row = header_row.child(
                    div()
                        .flex_1()
                        .py_1()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_SECONDARY))
                        .child(h.clone()),
                );
            }
            table = table.child(header_row);
        }

        for (idx, row) in rows.iter().enumerate() {
            let mut row_el = div().flex().w_full().bg(rgb(if idx % 2 == 0 {
                BG_CARD
            } else {
                BG_CARD_ALT
            }));
            for (col_idx, cell) in row.iter().enumerate() {
                row_el = row_el.child(
                    div()
                        .flex_1()
                        .py_1()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(if col_idx == 0 {
                            TEXT_MUTED
                        } else {
                            TEXT_PRIMARY
                        }))
                        .child(cell.clone()),
                );
            }
            table = table.child(row_el);
        }

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(title),
            )
            .child(table)
    }

    fn render_reset_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("reset-modal-scrim")
            .absolute()
            .inset_0()
            .bg(rgba(OVERLAY_SCRIM))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w_full()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_MENU))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Confirm Reset"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(
                                "Restore fan curves to Factory Default and remove active \
                                 configuration? You will need to run Setup again before applying \
                                 custom profiles.",
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button_secondary("btn-reset-cancel", "Cancel", true).on_click(
                                    cx.listener(|this, _, _, cx| this.cancel_reset(cx)),
                                ),
                            )
                            .child(
                                button_danger("btn-reset-confirm", "Reset to Factory Default")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.confirm_reset(cx)),
                                    ),
                            ),
                    ),
            )
    }

    fn render_update_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut card = div()
            .w_full()
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_MENU))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3();

        match &self.update_modal {
            UpdateModalState::Hidden => {}
            UpdateModalState::Checking => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Check for Updates"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child("Checking GitHub Releases for updates…"),
                    )
                    .child(
                        div().flex().justify_end().child(
                            button_secondary("btn-update-cancel", "Cancel", true).on_click(
                                cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                            ),
                        ),
                    );
            }
            UpdateModalState::UpToDate { current } => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("You Are Up to Date"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SUCCESS))
                            .child(format!("You are up to date (v{current}).")),
                    )
                    .child(
                        div().flex().justify_end().child(
                            button_secondary("btn-update-close", "Close", true).on_click(
                                cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                            ),
                        ),
                    );
            }
            UpdateModalState::Ahead { current, latest } => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Development Version"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(format!(
                                "Running newer/development version (v{current}; latest release is v{latest})."
                            )),
                    )
                    .child(
                        div().flex().justify_end().child(
                            button_secondary("btn-update-close", "Close", true).on_click(
                                cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                            ),
                        ),
                    );
            }
            UpdateModalState::Available { info } => {
                let version_line = format!("v{} → v{}", info.current_version, info.latest_version);
                let notes = truncate_release_notes(&info.release_notes, MAX_RELEASE_NOTES_CHARS);
                let url = info.release_url.clone();
                let url_display = url.clone();

                card = card
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Update Available"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_ACCENT))
                            .child(version_line),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .bg(rgb(BG_CARD))
                            .text_xs()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(notes),
                    )
                    .child(
                        div()
                            .id("link-release-notes")
                            .text_xs()
                            .text_color(rgb(TEXT_ACCENT))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(TEXT_PRIMARY)))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.open_url(&url);
                            }))
                            .child(url_display),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER_WARN))
                            .bg(rgb(BG_WARN_BOX))
                            .text_xs()
                            .text_color(rgb(TEXT_WARN))
                            .child(RESTART_WARNING_COPY),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button_secondary("btn-update-cancel", "Cancel", true).on_click(
                                    cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                                ),
                            )
                            .child(
                                button_primary("btn-update-confirm", "Update & Restart", true)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.confirm_update(cx)),
                                    ),
                            ),
                    );
            }
            UpdateModalState::Updating { target_version } => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("Updating to v{target_version}…")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(
                                "Downloading, verifying SHA-256 checksum, replacing binaries, \
                                 and restarting asus-fan-watch.service. The app will restart \
                                 automatically when finished.",
                            ),
                    );
            }
            UpdateModalState::Error { message } => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_ERROR))
                            .child("Update Error"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(message.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button_secondary("btn-update-close", "Close", true).on_click(
                                    cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                                ),
                            )
                            .child(
                                button_primary("btn-update-retry", "Retry", true).on_click(
                                    cx.listener(|this, _, _, cx| this.retry_update_check(cx)),
                                ),
                            ),
                    );
            }
        }

        div()
            .id("update-modal-scrim")
            .absolute()
            .inset_0()
            .bg(rgba(OVERLAY_SCRIM))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(card)
    }
}

impl Render for FanSwitcherApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let initialized = self.status.initialized;
        let can_apply = initialized && !self.busy;

        div()
            .relative()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                if this.handle_escape(cx) {
                    window.remove_window();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_tools_menu(cx)),
            )
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG_ROOT))
            .text_color(rgb(TEXT_PRIMARY))
            .p_4()
            .gap_3()
            .child(self.render_top_bar(cx))
            .child(self.render_telemetry_card())
            .when(!initialized, |el| el.child(self.render_uninitialized_body(cx)))
            .when(initialized, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Choose a fan profile and click Apply:"),
                )
                .child(self.render_mode_radios(cx))
                .child(self.render_curve_table())
            })
            .when_some(self.feedback.as_ref(), |el, (is_err, msg)| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(if *is_err { TEXT_ERROR } else { TEXT_SUCCESS }))
                        .child(msg.clone()),
                )
            })
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when(initialized, |row| {
                        row.child(button_primary("btn-apply", "Apply", can_apply).when(
                            can_apply,
                            |btn| btn.on_click(cx.listener(|this, _, _, cx| this.apply_choice(cx))),
                        ))
                    })
                    .child(
                        button_secondary("btn-close", "Close", true).on_click(
                            cx.listener(|_, _, window, _| {
                                window.remove_window();
                            }),
                        ),
                    ),
            )
            .when(self.confirm_reset_open, |el| el.child(self.render_reset_modal(cx)))
            .when(self.update_modal.is_visible(), |el| {
                el.child(self.render_update_modal(cx))
            })
    }
}
