use std::env;
use std::sync::Arc;

use gpui::{prelude::*, AnyWindowHandle, App, KeyBinding, QuitMode};
use gpui_platform::application;

use asusfangui::app::FanSwitcherApp;
use asusfangui::host::run_host;
use asusfangui::ipc::{parse_ui_window_arg, HostIpcBridge, InitialView};
use asusfangui::views::CloseWindow;

fn run_ui_window(view: InitialView) {
    // SAFETY: `isatty` only queries whether inherited stdin is a terminal.
    let piped = unsafe { libc::isatty(libc::STDIN_FILENO) == 0 };

    application().run(move |cx: &mut App| {
        cx.set_quit_mode(QuitMode::Explicit);
        cx.bind_keys([KeyBinding::new("escape", CloseWindow, None)]);

        let app_entity = cx.new(FanSwitcherApp::new);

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
            if piped {
                this.attach_host_ipc(Arc::new(HostIpcBridge::from_stdio()), cx);
            }
            this.open_initial_view(view, cx);
        });
    });
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some(view) = parse_ui_window_arg(args.iter().cloned()) {
        run_ui_window(view);
        return;
    }

    let minimized = args.iter().any(|arg| arg == "--minimized");
    let code = run_host(minimized);
    std::process::exit(code);
}
