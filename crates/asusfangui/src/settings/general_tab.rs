//! General tab for the Settings window: Appearance picker, polling interval,
//! read-only watcher status, system tray/autostart toggles, and file locations.

use std::path::Path;
use std::sync::atomic::Ordering;

use asus_fan_core::watcher::ServiceState;
use gpui::{div, prelude::*, px, rgb, Context, FontWeight};

use super::SettingsView;
use crate::app::FanSwitcherApp;
use crate::autostart::resolve_autostart_path;
use crate::autostart::sync_autostart_file;
use crate::backend::{installed_icon_path, resolve_gui_executable};
use crate::settings_store::{
    save_settings, GuiSettings, ThemeMode, MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS,
    POLL_PRESETS,
};
use crate::theme::{ResolvedTheme, ThemePalette};
use crate::widgets::stepper_button;

const THEME_OPTIONS: [(ThemeMode, &str, &str); 3] = [
    (ThemeMode::System, "theme-mode-system", "Follow System"),
    (ThemeMode::Light, "theme-mode-light", "Light"),
    (ThemeMode::Dark, "theme-mode-dark", "Dark"),
];

fn theme_mode_label(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "Follow System",
        ThemeMode::Light => "Light",
        ThemeMode::Dark => "Dark",
    }
}

fn resolved_theme_label(resolved: ResolvedTheme) -> &'static str {
    match resolved {
        ResolvedTheme::Light => "Light",
        ResolvedTheme::Dark => "Dark",
    }
}

fn service_state_badge(
    state: Option<ServiceState>,
    palette: &ThemePalette,
) -> (&'static str, u32, u32, u32) {
    match state {
        Some(ServiceState::Active) => (
            "Active",
            palette.text_success,
            palette.bg_menu,
            palette.border_subtle,
        ),
        Some(ServiceState::Inactive) => (
            "Inactive",
            palette.text_muted,
            palette.bg_menu,
            palette.border_subtle,
        ),
        Some(ServiceState::Failed) => (
            "Failed",
            palette.text_error,
            palette.bg_error_row,
            palette.border_error,
        ),
        Some(ServiceState::Unknown) => (
            "Unknown",
            palette.text_warn,
            palette.bg_warn_box,
            palette.border_warn,
        ),
        None => (
            "Checking…",
            palette.text_muted,
            palette.bg_menu,
            palette.border_subtle,
        ),
    }
}

fn tray_host_badge(available: bool, palette: &ThemePalette) -> (&'static str, u32, u32, u32) {
    if available {
        (
            "Connected",
            palette.text_success,
            palette.bg_menu,
            palette.border_subtle,
        )
    } else {
        (
            "Unavailable",
            palette.text_warn,
            palette.bg_warn_box,
            palette.border_warn,
        )
    }
}

pub(super) fn build_poll_interval_settings(
    raw_secs: u64,
    minimize_to_tray: bool,
    start_minimized: bool,
    theme: ThemeMode,
) -> GuiSettings {
    GuiSettings {
        version: 1,
        poll_interval_secs: raw_secs.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS),
        minimize_to_tray,
        start_minimized,
        theme,
    }
}

pub(super) fn current_gui_settings(app: &FanSwitcherApp) -> GuiSettings {
    build_poll_interval_settings(
        app.poll_interval_secs.load(Ordering::Relaxed),
        app.minimize_to_tray,
        app.start_minimized,
        app.theme_mode,
    )
}

/// Persist `settings.theme` to `settings.json` while keeping the in-memory selection on error.
pub(crate) fn persist_theme_mode(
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
        Ok(()) => (
            false,
            format!("Saved — theme set to {}.", theme_mode_label(settings.theme)),
        ),
        Err(err) => (
            true,
            format!("Updated in memory only (failed to save settings.json: {err})."),
        ),
    }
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
    palette: &ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = palette.bg_hover;
    div()
        .id(id)
        .px_2p5()
        .py_2()
        .rounded_sm()
        .border_1()
        .border_color(rgb(palette.border_subtle))
        .bg(rgb(palette.bg_card_alt))
        .flex()
        .items_start()
        .gap_2p5()
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(hover_bg)))
        .child(
            div()
                .mt_0p5()
                .w(px(16.0))
                .h(px(16.0))
                .flex_shrink_0()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if checked {
                    palette.bg_btn_primary
                } else {
                    palette.border_subtle
                }))
                .bg(rgb(if checked {
                    palette.bg_btn_primary
                } else {
                    palette.bg_menu
                }))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(palette.text_on_accent))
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
                        .text_color(rgb(palette.text_primary))
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_muted))
                        .child(description),
                ),
        )
}

impl SettingsView {
    pub(super) fn apply_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        let (settings_path, settings) = self.app.update(cx, |app, cx| {
            app.set_theme_mode(mode);
            cx.notify();
            (app.settings_path.clone(), current_gui_settings(app))
        });
        let result = persist_theme_mode(settings_path.as_deref(), &settings);
        if !result.0 {
            self.app.read(cx).notify_host_settings_reloaded();
        }
        self.theme_save_status = Some(result);
        cx.notify();
    }

    pub(super) fn apply_poll_interval(&mut self, raw_secs: u64, cx: &mut Context<Self>) {
        let secs = raw_secs.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        let (settings_path, settings) = self.app.update(cx, |app, cx| {
            app.set_poll_interval_secs(secs);
            cx.notify();
            (
                app.settings_path.clone(),
                build_poll_interval_settings(
                    secs,
                    app.minimize_to_tray,
                    app.start_minimized,
                    app.theme_mode,
                ),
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
                self.app.read(cx).notify_host_settings_reloaded();
                self.poll_save_status = Some((false, format!("Saved — polling every {secs}s.")));
            }
            Err(err) => {
                self.poll_save_status =
                    Some((true, format!("Failed to save settings.json: {err}")));
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_minimize_to_tray(&mut self, cx: &mut Context<Self>) {
        let (settings_path, next, settings) = {
            let app = self.app.read(cx);
            let next = !app.minimize_to_tray;
            let mut settings = current_gui_settings(app);
            settings.minimize_to_tray = next;
            (app.settings_path.clone(), next, settings)
        };

        let result = persist_minimize_to_tray(settings_path.as_deref(), &settings);
        if !result.0 || settings_path.is_none() {
            let persisted = !result.0;
            self.app.update(cx, |app, cx| {
                app.set_minimize_to_tray(next);
                if persisted {
                    app.notify_host_settings_reloaded();
                }
                cx.notify();
            });
        }
        self.tray_save_status = Some(result);
        cx.notify();
    }

    pub(super) fn toggle_start_minimized(&mut self, cx: &mut Context<Self>) {
        let (settings_path, next, settings) = {
            let app = self.app.read(cx);
            let next = !app.start_minimized;
            let mut settings = current_gui_settings(app);
            settings.start_minimized = next;
            (app.settings_path.clone(), next, settings)
        };

        let autostart_path = resolve_autostart_path();
        let exec_path = resolve_gui_executable();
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
                app.notify_host_settings_reloaded();
                cx.notify();
            });
        }
        self.tray_save_status = Some(result);
        cx.notify();
    }

    pub(super) fn render_general_tab(
        &self,
        palette: &ThemePalette,
        resolved: ResolvedTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = palette.bg_hover;
        let app = self.app.read(cx);
        let theme_mode = app.theme_mode;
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

        let (svc_label, svc_fg, svc_bg, svc_border) =
            service_state_badge(self.watch_service_state, palette);
        let (tray_label, tray_fg, tray_bg, tray_border) = tray_host_badge(tray_available, palette);
        let can_dec = current_secs > MIN_POLL_INTERVAL_SECS;
        let can_inc = current_secs < MAX_POLL_INTERVAL_SECS;

        let mut theme_buttons = div().flex().items_center().gap_2();
        for (mode, id, label) in THEME_OPTIONS {
            let selected = theme_mode == mode;
            theme_buttons = theme_buttons.child(
                div()
                    .id(id)
                    .px_3()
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
                        palette.bg_menu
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
                        palette.text_primary
                    }))
                    .cursor_pointer()
                    .when(!selected, |el| el.hover(move |s| s.bg(rgb(hover_bg))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_theme_mode(mode, cx);
                    }))
                    .child(label),
            );
        }

        let theme_hint = match theme_mode {
            ThemeMode::System => {
                format!(
                    "Following system theme ({})",
                    resolved_theme_label(resolved)
                )
            }
            ThemeMode::Light => "Always using ASUS Blue Ambience Light theme.".to_string(),
            ThemeMode::Dark => "Always using ASUS Midnight Blue Dark theme.".to_string(),
        };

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
                        palette.bg_btn_primary
                    } else {
                        palette.border_subtle
                    }))
                    .bg(rgb(if selected {
                        palette.bg_btn_primary
                    } else {
                        palette.bg_menu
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
                        palette.text_primary
                    }))
                    .cursor_pointer()
                    .when(!selected, |el| el.hover(move |s| s.bg(rgb(hover_bg))))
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
            .child(self.render_battery_charge_limit_card(palette, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_card))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child("Appearance"),
                    )
                    .child(div().text_xs().text_color(rgb(palette.text_secondary)).child(
                        "Choose Light, Dark, or follow your desktop color scheme automatically. \
                         Applies immediately across all windows.",
                    ))
                    .child(theme_buttons)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.text_muted))
                            .child(theme_hint),
                    )
                    .when_some(self.theme_save_status.as_ref(), |el, (is_err, msg)| {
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
                    .flex_col()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_card))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child("Telemetry Polling Interval"),
                    )
                    .child(div().text_xs().text_color(rgb(palette.text_secondary)).child(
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
                                    .text_color(rgb(palette.text_muted))
                                    .child("Quick presets:"),
                            )
                            .child(presets),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette.text_muted))
                                    .child(format!(
                                "Fine-tune ({MIN_POLL_INTERVAL_SECS}–{MAX_POLL_INTERVAL_SECS}s):"
                            )),
                            )
                            .child(stepper_button("btn-poll-dec", "−", can_dec, palette).when(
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
                                    .text_color(rgb(palette.text_primary))
                                    .child(format!("{current_secs}s")),
                            )
                            .child(stepper_button("btn-poll-inc", "+", can_inc, palette).when(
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
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_card))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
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
                                    .text_color(rgb(palette.text_secondary))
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
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_card))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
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
                                    .text_color(rgb(palette.text_secondary))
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
                            palette,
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
                            palette,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_start_minimized(cx);
                        })),
                    )
                    .when_some(self.tray_save_status.as_ref(), |el, (is_err, msg)| {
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
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(palette.border_subtle))
                    .bg(rgb(palette.bg_card))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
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
                                    .text_color(rgb(palette.text_muted))
                                    .child("GUI settings:"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette.text_secondary))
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
                                    .text_color(rgb(palette.text_muted))
                                    .child("Backend event log:"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette.text_secondary))
                                    .child(events_log_path_text),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_store::load_settings;
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "asusfangui_settings_general_{prefix}_{}_{}",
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
        for palette in [ThemePalette::light(), ThemePalette::dark()] {
            assert_eq!(
                tray_host_badge(true, &palette),
                (
                    "Connected",
                    palette.text_success,
                    palette.bg_menu,
                    palette.border_subtle
                )
            );
            assert_eq!(
                tray_host_badge(false, &palette),
                (
                    "Unavailable",
                    palette.text_warn,
                    palette.bg_warn_box,
                    palette.border_warn
                )
            );
        }
    }

    #[test]
    fn build_poll_interval_settings_preserves_tray_and_theme_preferences() {
        let updated = build_poll_interval_settings(100, false, true, ThemeMode::Light);
        assert_eq!(updated.version, 1);
        assert_eq!(updated.poll_interval_secs, MAX_POLL_INTERVAL_SECS);
        assert!(!updated.minimize_to_tray);
        assert!(updated.start_minimized);
        assert_eq!(updated.theme, ThemeMode::Light);

        let clamped_low = build_poll_interval_settings(0, true, false, ThemeMode::Dark);
        assert_eq!(clamped_low.poll_interval_secs, MIN_POLL_INTERVAL_SECS);
        assert!(clamped_low.minimize_to_tray);
        assert!(!clamped_low.start_minimized);
        assert_eq!(clamped_low.theme, ThemeMode::Dark);
    }

    #[test]
    fn persist_theme_mode_preserves_other_settings_and_reports_missing_path() {
        let tmp = TempDir::new("theme_mode");
        let settings_path = tmp.path.join("settings.json");

        let initial = GuiSettings {
            version: 1,
            poll_interval_secs: 7,
            minimize_to_tray: false,
            start_minimized: true,
            theme: ThemeMode::System,
        };
        save_settings(&settings_path, &initial).expect("save initial settings");

        let updated = GuiSettings {
            theme: ThemeMode::Dark,
            ..initial
        };
        let (is_err, msg) = persist_theme_mode(Some(&settings_path), &updated);
        assert!(!is_err, "unexpected error: {msg}");

        let reloaded = load_settings(&settings_path);
        assert_eq!(reloaded.poll_interval_secs, 7);
        assert!(!reloaded.minimize_to_tray);
        assert!(reloaded.start_minimized);
        assert_eq!(reloaded.theme, ThemeMode::Dark);

        let (missing_err, missing_msg) = persist_theme_mode(None, &updated);
        assert!(missing_err);
        assert!(
            missing_msg.contains("Updated in memory only"),
            "unexpected message: {missing_msg}"
        );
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
            theme: ThemeMode::Dark,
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
        assert_eq!(reloaded.theme, ThemeMode::Dark);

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
            theme: ThemeMode::Light,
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
        assert_eq!(reloaded.theme, ThemeMode::Light);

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
        assert_eq!(reloaded_off.theme, ThemeMode::Light);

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

        let (no_icon_err, no_icon_msg) = persist_start_minimized(
            Some(&settings_path),
            &enabled_settings,
            Some(&autostart_path),
            Some(&exec_path),
            None,
        );
        assert!(!no_icon_err, "unexpected error: {no_icon_msg}");
        let fallback_desktop = fs::read_to_string(&autostart_path).expect("read fallback desktop");
        assert!(
            fallback_desktop.contains("Icon=asusfangui\n"),
            "expected Icon=asusfangui fallback, got:\n{fallback_desktop}"
        );
    }
}
