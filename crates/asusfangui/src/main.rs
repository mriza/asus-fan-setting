use gpui::{
    prelude::*, px, size, AnyWindowHandle, App, AsyncApp, Bounds, KeyBinding, TitlebarOptions,
    WindowBounds, WindowId, WindowOptions,
};
use gpui_platform::application;

use asusfangui::app::{
    FanSwitcherApp, WINDOW_INITIAL_HEIGHT_PX, WINDOW_MIN_HEIGHT_PX, WINDOW_TITLE, WINDOW_WIDTH_PX,
};
use asusfangui::views::CloseWindow;

fn main() {
    application().run(|cx: &mut App| {
        cx.bind_keys([KeyBinding::new("escape", CloseWindow, None)]);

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

        let open_task = cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let focus_handle = cx.focus_handle();
                focus_handle.focus(window, cx);
                FanSwitcherApp::new(focus_handle, cx)
            })
        });

        cx.spawn(async move |cx: &mut AsyncApp| {
            let main_handle = match open_task.await {
                Ok(handle) => handle,
                Err(err) => {
                    eprintln!("failed to open main window: {err}");
                    cx.update(|cx| cx.quit());
                    return;
                }
            };

            cx.update(|cx| {
                let Ok(app_entity) = main_handle.entity(cx) else {
                    cx.quit();
                    return;
                };
                let main_window_id: WindowId = AnyWindowHandle::from(main_handle).window_id();

                cx.on_window_closed(move |cx, closed_id| {
                    if closed_id == main_window_id {
                        let (settings_win, logs_win) = app_entity.update(cx, |this, _| {
                            (this.settings_window.take(), this.logs_window.take())
                        });
                        if let Some(handle) = settings_win {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        }
                        if let Some(handle) = logs_win {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        }
                        cx.quit();
                        return;
                    }

                    app_entity.update(cx, |this, _| {
                        if this
                            .settings_window
                            .is_some_and(|h| AnyWindowHandle::from(h).window_id() == closed_id)
                        {
                            this.settings_window = None;
                        }
                        if this
                            .logs_window
                            .is_some_and(|h| AnyWindowHandle::from(h).window_id() == closed_id)
                        {
                            this.logs_window = None;
                        }
                    });
                })
                .detach();

                cx.activate(true);
            });
        })
        .detach();
    });
}
