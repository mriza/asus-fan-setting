use gpui::{
    prelude::*, px, size, App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions,
};
use gpui_platform::application;

use asusfangui::app::{
    FanSwitcherApp, WINDOW_INITIAL_HEIGHT_PX, WINDOW_MIN_HEIGHT_PX, WINDOW_TITLE, WINDOW_WIDTH_PX,
};
use asusfangui::views::CloseWindow;

fn main() {
    application().run(|cx: &mut App| {
        cx.bind_keys([KeyBinding::new("escape", CloseWindow, None)]);
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(
            None,
            size(px(WINDOW_WIDTH_PX), px(WINDOW_INITIAL_HEIGHT_PX)),
            cx,
        );

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            is_resizable: false,
            window_min_size: Some(size(px(WINDOW_WIDTH_PX), px(WINDOW_MIN_HEIGHT_PX))),
            app_id: Some("asusfangui".to_string()),
            ..Default::default()
        };

        cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let focus_handle = cx.focus_handle();
                focus_handle.focus(window, cx);
                FanSwitcherApp::new(focus_handle, cx)
            })
        })
        .detach_and_log_err(cx);

        cx.activate(true);
    });
}
