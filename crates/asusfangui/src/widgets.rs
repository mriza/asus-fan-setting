//! Shared themed GPUI button and stepper helpers.

// Consumed by view migrations in Tasks 6 and 7.
#![allow(dead_code)]

use gpui::{div, prelude::*, rgb, FontWeight};

use crate::theme::ThemePalette;

/// Primary ASUS Corporate Blue action button.
pub(crate) fn button_primary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    palette: &ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = palette.bg_btn_primary_hover;
    let mut el = div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(palette.bg_btn_primary))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette.text_on_accent))
        .child(label);
    if enabled {
        el = el.cursor_pointer().hover(move |s| s.bg(rgb(hover_bg)));
    } else {
        el = el.opacity(0.5);
    }
    el
}

/// Secondary outlined button.
pub(crate) fn button_secondary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    palette: &ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = palette.bg_hover;
    let mut el = div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border_subtle))
        .bg(rgb(palette.bg_btn_secondary))
        .text_sm()
        .text_color(rgb(palette.text_primary))
        .child(label);
    if enabled {
        el = el.cursor_pointer().hover(move |s| s.bg(rgb(hover_bg)));
    } else {
        el = el.opacity(0.5);
    }
    el
}

/// Destructive danger action button with high-contrast text.
pub(crate) fn button_danger(
    id: &'static str,
    label: &'static str,
    palette: &ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = palette.bg_btn_danger_hover;
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(palette.bg_btn_danger))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette.text_on_accent))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(hover_bg)))
        .child(label)
}

/// Compact stepper adjustment button.
pub(crate) fn stepper_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    palette: &ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = palette.bg_hover;
    let mut el = div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(rgb(palette.border_subtle))
        .bg(rgb(palette.bg_menu))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette.text_primary))
        .child(label);
    if enabled {
        el = el.cursor_pointer().hover(move |s| s.bg(rgb(hover_bg)));
    } else {
        el = el.opacity(0.4);
    }
    el
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_widget_builders_construct_for_light_and_dark_palettes() {
        for palette in [ThemePalette::light(), ThemePalette::dark()] {
            for enabled in [true, false] {
                let _ = button_primary("p", "Apply", enabled, &palette);
                let _ = button_secondary("s", "Close", enabled, &palette);
                let _ = stepper_button("st", "+", enabled, &palette);
            }
            let _ = button_danger("d", "Reset", &palette);
        }
    }
}
