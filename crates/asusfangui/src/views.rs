//! GPUI views for the compact main switcher window and confirmation modals.

use asus_fan_core::event_log::LogLevel;
use asus_fan_core::power_mode::display_power_mode_label;
use asus_fan_core::APP_VERSION;
use gpui::{
    actions, deferred, div, img, prelude::*, px, rgb, rgba, Context, Entity, FocusHandle,
    FontWeight, ImageSource, MouseButton, Window,
};

use crate::app::{
    format_gpu_temp, manual_profile_label, FanSwitcherApp, MainModeChoice, MANUAL_PROFILE_OPTIONS,
};
use crate::logs_model::{latest_alert_level, LogFilter};
use crate::theme::ThemePalette;
use crate::update_modal_view::render_update_modal;
use crate::widgets::{button_danger, button_primary, button_secondary};

actions!(asusfangui, [CloseWindow]);

pub const READ_ONLY_BANNER_COPY: &str =
    "Read-only mode: ask an administrator to run sudo usermod -aG asusfan <username> \
     and log back in to enable fan control.";

/// Format `READ_ONLY_BANNER_COPY` with `username`, falling back to `<username>`.
pub fn format_read_only_banner(username: Option<&str>) -> String {
    let trimmed = username.map(str::trim).filter(|u| !u.is_empty());
    match trimmed {
        Some(user) => READ_ONLY_BANNER_COPY.replace("<username>", user),
        None => READ_ONLY_BANNER_COPY.to_string(),
    }
}

/// Resolve the current user name from `USER` or `LOGNAME` for guidance copy.
pub(crate) fn current_user_label() -> Option<String> {
    std::env::var("USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("LOGNAME")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

/// Render the compact warning banner shown when the user lacks hardware control access.
pub(crate) fn render_read_only_banner(palette: &ThemePalette) -> impl IntoElement {
    let message = format_read_only_banner(current_user_label().as_deref());
    div()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border_warn))
        .bg(rgb(palette.bg_warn_box))
        .text_xs()
        .text_color(rgb(palette.text_warn))
        .child(message)
}

const MAIN_MODE_RADIOS: [(MainModeChoice, &str, &str); 3] = [
    (
        MainModeChoice::Factory,
        "radio-factory",
        "Factory Default — Original hardware fan curve",
    ),
    (
        MainModeChoice::Auto,
        "radio-auto",
        "Auto — Follow system Power Mode",
    ),
    (
        MainModeChoice::Manual,
        "radio-manual",
        "Manual — Fixed profile",
    ),
];

fn format_rpm(value: Option<i32>) -> String {
    match value {
        Some(rpm) => format!("{rpm} RPM"),
        None => "- RPM".to_string(),
    }
}

impl FanSwitcherApp {
    fn render_top_bar(&self, palette: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
        div()
            .flex()
            .items_center()
            .justify_between()
            .pb_2()
            .border_b_1()
            .border_color(rgb(palette.border_subtle))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        img(ImageSource::Image(self.app_logotype.clone()))
                            .w(px(74.0))
                            .h(px(16.0)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child("Fan Curve Switcher"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.text_muted))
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
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_card))
                    .text_xs()
                    .text_color(rgb(palette.text_secondary))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_tools_menu(cx)))
                    .child("Tools ▾"),
            )
    }

    fn render_tools_dropdown(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let initialized = self.status.initialized;
        let hover_bg = palette.bg_hover;
        div()
            .id("tools-dropdown")
            .absolute()
            .right(px(16.0))
            .top(px(50.0))
            .w(px(210.0))
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border_subtle))
            .bg(rgb(palette.bg_menu))
            .shadow_lg()
            .py_1()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("menu-settings")
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings_window(cx)))
                    .child("Settings…"),
            )
            .child(
                div()
                    .id("menu-view-logs")
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_logs_window(None, cx)))
                    .child("View Logs…"),
            )
            .child(
                div()
                    .id("menu-refresh")
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_status(cx)))
                    .child("Refresh Status"),
            )
            .child(
                div()
                    .id("menu-check-updates")
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_update_check(cx)))
                    .child("Check for Updates…"),
            )
            .child(div().h(px(1.0)).my_1().bg(rgb(palette.border_subtle)))
            .child({
                let can_reset = initialized && self.can_control_hardware && !self.busy;
                let mut item = div()
                    .id("menu-reset-factory")
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(if initialized && self.can_control_hardware {
                        palette.text_error
                    } else {
                        palette.text_muted
                    }))
                    .child("Reset to Factory Default");
                if can_reset {
                    item = item
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .on_click(cx.listener(|this, _, _, cx| this.open_reset_confirm(cx)));
                } else {
                    item = item.opacity(0.5);
                }
                item
            })
    }

    fn render_manual_dropdown(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
        let mut menu = div()
            .id("manual-profile-dropdown")
            .absolute()
            .right(px(24.0))
            .top(px(172.0))
            .w(px(195.0))
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border_subtle))
            .bg(rgb(palette.bg_menu))
            .shadow_lg()
            .py_1()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });

        for (id, label) in MANUAL_PROFILE_OPTIONS {
            let selected = self.manual_profile == id;
            menu = menu.child(
                div()
                    .id(format!("manual-opt-{id}"))
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .bg(rgb(if selected {
                        palette.bg_hover
                    } else {
                        palette.bg_menu
                    }))
                    .text_color(rgb(if selected {
                        palette.text_accent
                    } else {
                        palette.text_primary
                    }))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_manual_profile(id, cx);
                    }))
                    .child(label)
                    .when(selected, |el| el.child("✓")),
            );
        }
        menu
    }

    fn render_telemetry_card(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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

        let alert = latest_alert_level(&self.log_entries);

        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border_subtle))
            .bg(rgb(palette.bg_card))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_muted))
                    .child(hwmon_line),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_secondary))
                    .child(power_mode_line),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child(active_curve_line),
                    )
                    .when_some(alert, |row, level| {
                        let (label, fg, bg, border) = match level {
                            LogLevel::Warn => (
                                "⚠ Warning · View Logs",
                                palette.text_warn,
                                palette.bg_warn_box,
                                palette.border_warn,
                            ),
                            LogLevel::Error => (
                                "⚠ Error · View Logs",
                                palette.text_error,
                                palette.bg_error_row,
                                palette.border_error,
                            ),
                            LogLevel::Info => unreachable!(),
                        };
                        row.child(
                            div()
                                .id("telemetry-alert-badge")
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(border))
                                .bg(rgb(bg))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(fg))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_logs_window(Some(LogFilter::WarningsAndErrors), cx);
                                }))
                                .child(label),
                        )
                    }),
            )
            .child(div().h(px(1.0)).my_1().bg(rgb(palette.border_subtle)))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .child(cpu_line),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_primary))
                    .child(gpu_line),
            )
    }

    fn render_uninitialized_body(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let enabled = self.can_control_hardware && !self.busy;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border_subtle))
            .bg(rgb(palette.bg_card))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_secondary))
                    .child(
                        "Fan profiles are not set up yet. Click 'Setup Fan Profiles' to capture \
                         factory values and generate Quiet, Balanced, and Performance curves.",
                    ),
            )
            .child(
                div().flex().justify_start().child(
                    button_primary("btn-setup", "Setup Fan Profiles", enabled, palette)
                        .when(enabled, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| this.do_setup(cx)))
                        }),
                ),
            )
    }

    fn render_mode_radios(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
        let controls_enabled = self.can_control_hardware && !self.busy;
        let manual_enabled = controls_enabled && self.mode_choice == MainModeChoice::Manual;
        let selected_label = manual_profile_label(&self.manual_profile);
        let mut dropdown_btn = div()
            .id("manual-profile-button")
            .w(px(195.0))
            .px_2p5()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if self.manual_dropdown_open {
                palette.text_accent
            } else {
                palette.border_subtle
            }))
            .bg(rgb(palette.bg_menu))
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(rgb(if manual_enabled {
                palette.text_primary
            } else {
                palette.text_muted
            }))
            .child(selected_label)
            .child("▾");

        if manual_enabled {
            dropdown_btn = dropdown_btn
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(hover_bg)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_manual_dropdown(cx)));
        } else if controls_enabled {
            dropdown_btn = dropdown_btn.opacity(0.45);
        }

        let mut dropdown_slot = Some(dropdown_btn);
        let mut container = div().flex().flex_col().gap_1();
        for (choice, row_id, label) in MAIN_MODE_RADIOS {
            let selected = self.mode_choice == choice;
            let is_manual_row = choice == MainModeChoice::Manual;
            let mut row = div()
                .id(row_id)
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(if selected {
                    palette.bg_card
                } else {
                    palette.bg_root
                }))
                .border_1()
                .border_color(rgb(if selected {
                    palette.bg_btn_primary
                } else {
                    palette.bg_root
                }));

            if controls_enabled {
                row = row
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_mode_choice(choice, cx);
                    }));
            } else {
                row = row.opacity(0.45);
            }

            container = container.child(
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(14.0))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.text_accent
                                } else {
                                    palette.text_muted
                                }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(selected, |dot| {
                                    dot.child(
                                        div()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(rgb(palette.text_accent)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(if selected {
                                    palette.text_primary
                                } else {
                                    palette.text_secondary
                                }))
                                .child(label),
                        ),
                )
                .when_some(
                    if is_manual_row {
                        dropdown_slot.take()
                    } else {
                        None
                    },
                    |row, btn| row.child(btn),
                ),
            );
        }

        container
    }

    fn render_reset_modal(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("reset-modal-scrim")
            .absolute()
            .inset_0()
            .bg(rgba(palette.overlay_scrim))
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
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_menu))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child("Confirm Reset"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.text_secondary))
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
                                button_secondary("btn-reset-cancel", "Cancel", true, palette)
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel_reset(cx))),
                            )
                            .child(
                                button_danger(
                                    "btn-reset-confirm",
                                    "Reset to Factory Default",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_reset(cx))),
                            ),
                    ),
            )
    }
}

/// Thin per-window view wrapper around the persistent `Entity<FanSwitcherApp>`.
pub struct MainWindowView {
    pub app: Entity<FanSwitcherApp>,
    pub focus_handle: FocusHandle,
}

impl MainWindowView {
    pub fn new(
        app: Entity<FanSwitcherApp>,
        focus_handle: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        cx.observe_window_appearance(window, |this, _, cx| {
            // FanSwitcherApp renders the themed body, so notify it directly on OS theme switches.
            this.app.update(cx, |_, cx| cx.notify());
            cx.notify();
        })
        .detach();
        Self { app, focus_handle }
    }
}

impl Render for MainWindowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                let should_close = this.app.update(cx, |app, cx| app.handle_escape(cx));
                if should_close {
                    window.remove_window();
                }
            }))
            .child(self.app.clone())
    }
}

impl Render for FanSwitcherApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = ThemePalette::for_mode(self.theme_mode, window.appearance());
        let initialized = self.status.initialized;
        let can_control = self.can_control_hardware;
        let can_apply = initialized && can_control && !self.busy;

        div()
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_menus(cx)),
            )
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(palette.bg_root))
            .text_color(rgb(palette.text_primary))
            .p_4()
            .gap_3()
            .child(self.render_top_bar(&palette, cx))
            .child(
                div()
                    .id("main-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!can_control, |el| {
                        el.child(render_read_only_banner(&palette))
                    })
                    .child(self.render_telemetry_card(&palette, cx))
                    .when(!initialized, |el| {
                        el.child(self.render_uninitialized_body(&palette, cx))
                    })
                    .when(initialized, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette.text_muted))
                                .child("Choose a fan mode and click Apply:"),
                        )
                        .child(self.render_mode_radios(&palette, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex_1().min_w_0().when_some(
                        self.feedback.as_ref(),
                        |el, (is_err, msg)| {
                            el.text_xs()
                                .text_color(rgb(if *is_err {
                                    palette.text_error
                                } else {
                                    palette.text_success
                                }))
                                .child(msg.clone())
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_2()
                            .when(initialized, |row| {
                                row.child(
                                    button_primary("btn-apply", "Apply", can_apply, &palette).when(
                                        can_apply,
                                        |btn| {
                                            btn.on_click(
                                                cx.listener(|this, _, _, cx| this.apply_choice(cx)),
                                            )
                                        },
                                    ),
                                )
                            })
                            .child(
                                button_secondary("btn-close", "Close", true, &palette).on_click(
                                    cx.listener(|_, _, window, _| {
                                        window.remove_window();
                                    }),
                                ),
                            ),
                    ),
            )
            .when(self.tools_menu_open, |el| {
                el.child(deferred(self.render_tools_dropdown(&palette, cx)))
            })
            .when(self.manual_dropdown_open && can_apply, |el| {
                el.child(deferred(self.render_manual_dropdown(&palette, cx)))
            })
            .when(self.confirm_reset_open, |el| {
                el.child(self.render_reset_modal(&palette, cx))
            })
            .when(self.update_modal.is_visible(), |el| {
                el.child(render_update_modal(self, &palette, cx))
            })
    }
}
