use std::env;
use std::sync::Arc;

use gpui::{prelude::*, AnyWindowHandle, App, KeyBinding, QuitMode};
use gpui_platform::application;

use asusfangui::app::{installed_icon_path, load_app_icon_bytes, FanSwitcherApp};
use asusfangui::tray::{probe_or_present_existing_instance, start_tray_or_present, StartupOutcome};
use asusfangui::views::CloseWindow;

fn main() {
    let minimized = env::args().skip(1).any(|arg| arg == "--minimized");

    application().run(move |cx: &mut App| {
        cx.set_quit_mode(QuitMode::Explicit);
        cx.bind_keys([KeyBinding::new("escape", CloseWindow, None)]);

        if probe_or_present_existing_instance(minimized) {
            cx.quit();
            return;
        }

        let app_entity = cx.new(FanSwitcherApp::new);
        let initial_snapshot = app_entity.read(cx).build_tray_snapshot();
        let icon_png = load_app_icon_bytes();
        let icon_theme_path = installed_icon_path()
            .and_then(|p| p.parent().map(Into::into))
            .filter(|d: &std::path::PathBuf| d.is_dir());

        let (tray, commands, available_at_start) =
            match start_tray_or_present(initial_snapshot, icon_png, icon_theme_path, minimized) {
                StartupOutcome::AlreadyRunning => {
                    cx.quit();
                    return;
                }
                StartupOutcome::Started {
                    tray,
                    commands,
                    available_at_start,
                } => (Arc::new(tray), commands, available_at_start),
            };

        let app_for_close = app_entity.clone();
        cx.on_window_closed(move |cx, closed_id| {
            app_for_close.update(cx, |this, cx| {
                if this
                    .main_window
                    .is_some_and(|h| AnyWindowHandle::from(h).window_id() == closed_id)
                {
                    this.main_window = None;
                    this.handle_main_window_closed(cx);
                    return;
                }
                let mut closed_secondary = false;
                if this
                    .settings_window
                    .is_some_and(|h| AnyWindowHandle::from(h).window_id() == closed_id)
                {
                    this.settings_window = None;
                    closed_secondary = true;
                }
                if this
                    .logs_window
                    .is_some_and(|h| AnyWindowHandle::from(h).window_id() == closed_id)
                {
                    this.logs_window = None;
                    closed_secondary = true;
                }
                if closed_secondary {
                    this.handle_secondary_window_closed(cx);
                }
            });
        })
        .detach();

        app_entity.update(cx, |this, cx| {
            this.attach_tray(tray, commands, cx);
            if !(minimized && available_at_start) {
                this.open_main_window(cx);
            }
        });
    });
}
