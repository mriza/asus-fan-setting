//! Extracted update modal view using live semantic `ThemePalette` tokens.

use gpui::{div, prelude::*, rgb, rgba, Context, FontWeight, MouseButton};

use crate::app::FanSwitcherApp;
use crate::theme::ThemePalette;
use crate::update_modal::{
    truncate_release_notes, UpdateModalState, MAX_RELEASE_NOTES_CHARS, PACKAGE_MANAGED_UPDATE_COPY,
    RESTART_WARNING_COPY,
};
use crate::widgets::{button_primary, button_secondary};

/// Render the update status / confirmation overlay modal for `FanSwitcherApp`.
pub(crate) fn render_update_modal(
    app: &FanSwitcherApp,
    palette: &ThemePalette,
    cx: &mut Context<FanSwitcherApp>,
) -> impl IntoElement {
    let mut card = div()
        .w_full()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border_subtle))
        .bg(rgb(palette.bg_menu))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3();

    match &app.update_modal {
        UpdateModalState::Hidden => {}
        UpdateModalState::Checking => {
            card = card
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text_primary))
                        .child("Check for Updates"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_secondary))
                        .child("Checking GitHub Releases for updates…"),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button_secondary(
                            "btn-update-check",
                            "Check Update",
                            false,
                            palette,
                        ))
                        .child(
                            button_secondary("btn-update-cancel", "Cancel", true, palette)
                                .on_click(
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
                        .text_color(rgb(palette.text_primary))
                        .child("You Are Up to Date"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_success))
                        .child(format!("You are up to date (v{current}).")),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button_secondary("btn-update-check", "Check Update", true, palette)
                                .on_click(cx.listener(|this, _, _, cx| this.open_update_check(cx))),
                        )
                        .child(
                            button_secondary("btn-update-close", "Close", true, palette).on_click(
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
                        .text_color(rgb(palette.text_primary))
                        .child("Development Version"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_secondary))
                        .child(format!(
                            "Running newer/development version (v{current}; latest release is \
                             v{latest})."
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button_secondary("btn-update-check", "Check Update", true, palette)
                                .on_click(cx.listener(|this, _, _, cx| this.open_update_check(cx))),
                        )
                        .child(
                            button_secondary("btn-update-close", "Close", true, palette).on_click(
                                cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                            ),
                        ),
                );
        }
        UpdateModalState::Available {
            info,
            self_update_supported,
        } => {
            let version_line = format!("v{} → v{}", info.current_version, info.latest_version);
            let notes = truncate_release_notes(&info.release_notes, MAX_RELEASE_NOTES_CHARS);
            let url = info.release_url.clone();
            let url_display = url.clone();
            let link_hover = palette.text_primary;
            let notice_copy = if *self_update_supported {
                RESTART_WARNING_COPY
            } else {
                PACKAGE_MANAGED_UPDATE_COPY
            };
            let show_update_now = *self_update_supported;

            card = card
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text_primary))
                        .child("Update Available"),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text_accent))
                        .child(version_line),
                )
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(palette.border_subtle))
                        .bg(rgb(palette.bg_card))
                        .text_xs()
                        .text_color(rgb(palette.text_secondary))
                        .child(notes),
                )
                .child(
                    div()
                        .id("link-release-notes")
                        .text_xs()
                        .text_color(rgb(palette.text_accent))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(rgb(link_hover)))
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
                        .border_color(rgb(palette.border_warn))
                        .bg(rgb(palette.bg_warn_box))
                        .text_xs()
                        .text_color(rgb(palette.text_warn))
                        .child(notice_copy),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button_secondary("btn-update-check", "Check Update", true, palette)
                                .on_click(cx.listener(|this, _, _, cx| this.open_update_check(cx))),
                        )
                        .when(show_update_now, |row| {
                            row.child(
                                button_primary("btn-update-now", "Update Now", true, palette)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.confirm_update(cx)),
                                    ),
                            )
                        })
                        .child(
                            button_secondary("btn-update-close", "Close", true, palette).on_click(
                                cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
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
                        .text_color(rgb(palette.text_primary))
                        .child(format!("Updating to v{target_version}…")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_secondary))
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
                        .text_color(rgb(palette.text_error))
                        .child("Update Error"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_secondary))
                        .child(message.clone()),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button_secondary("btn-update-check", "Check Update", true, palette)
                                .on_click(cx.listener(|this, _, _, cx| this.open_update_check(cx))),
                        )
                        .child(
                            button_secondary("btn-update-close", "Close", true, palette).on_click(
                                cx.listener(|this, _, _, cx| this.close_update_modal(cx)),
                            ),
                        ),
                );
        }
    }

    div()
        .id("update-modal-scrim")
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
        .child(card)
}
