use std::env;
use std::sync::Arc;

use gpui::{prelude::*, AnyWindowHandle, App, KeyBinding, QuitMode};
use gpui_platform::application;

use asusfangui::app::FanSwitcherApp;
use asusfangui::host::run_host;
use asusfangui::ipc::{parse_ui_window_arg, HostIpcBridge, InitialView};
use asusfangui::views::CloseWindow;

fn stdin_mode_is_pipe(mode: libc::mode_t) -> bool {
    (mode & libc::S_IFMT) == libc::S_IFIFO
}

fn stdin_is_pipe() -> bool {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fstat` writes metadata for the inherited stdin descriptor into `stat`.
    if unsafe { libc::fstat(libc::STDIN_FILENO, &mut stat) } != 0 {
        return false;
    }
    stdin_mode_is_pipe(stat.st_mode)
}

fn run_ui_window(view: InitialView) {
    let piped = stdin_is_pipe();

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

#[cfg(test)]
mod tests {
    use super::stdin_mode_is_pipe;

    #[test]
    fn stdin_mode_is_pipe_distinguishes_fifo_regular_and_char_device() {
        assert!(stdin_mode_is_pipe(libc::S_IFIFO));
        assert!(!stdin_mode_is_pipe(libc::S_IFREG));
        assert!(!stdin_mode_is_pipe(libc::S_IFCHR));
    }
}
