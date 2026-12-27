//! ASUS Corporate Blue semantic color palettes and live window appearance resolution.

use gpui::WindowAppearance;

use crate::settings_store::ThemeMode;

/// Resolved concrete theme variant used to select a `ThemePalette`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedTheme {
    Light,
    Dark,
}

/// Resolve a user `ThemeMode` against the current OS `WindowAppearance`.
pub fn resolve_theme(mode: ThemeMode, appearance: WindowAppearance) -> ResolvedTheme {
    match mode {
        ThemeMode::Light => ResolvedTheme::Light,
        ThemeMode::Dark => ResolvedTheme::Dark,
        ThemeMode::System => match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => ResolvedTheme::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ResolvedTheme::Dark,
        },
    }
}

/// Semantic RGB (`0xRRGGBB`) and RGBA (`0xRRGGBBAA`) color tokens for all GUI windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg_root: u32,
    pub bg_card: u32,
    pub bg_card_alt: u32,
    pub bg_menu: u32,
    pub bg_hover: u32,
    pub bg_btn_secondary: u32,
    pub bg_btn_primary: u32,
    pub bg_btn_primary_hover: u32,
    pub bg_btn_danger: u32,
    pub bg_btn_danger_hover: u32,
    pub bg_warn_box: u32,
    pub bg_error_row: u32,
    pub border_subtle: u32,
    pub border_warn: u32,
    pub border_error: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub text_accent: u32,
    pub text_on_accent: u32,
    pub text_warn: u32,
    pub text_success: u32,
    pub text_error: u32,
    pub overlay_scrim: u32,
    pub canvas_active_stroke: u32,
    pub canvas_handle_fill: u32,
    pub canvas_handle_selected_ring: u32,
    pub canvas_forbidden_fill: u32,
    pub canvas_factory_dash: u32,
    pub canvas_active_fill: u32,
    pub canvas_factory_fill: u32,
    pub canvas_crosshair_active: u32,
    pub canvas_crosshair_factory: u32,
    pub canvas_gridline: u32,
}

impl ThemePalette {
    /// ASUS Blue Ambience Light palette.
    pub const fn light() -> Self {
        Self {
            bg_root: 0xf3f6fa,
            bg_card: 0xffffff,
            bg_card_alt: 0xebf1f8,
            bg_menu: 0xffffff,
            bg_hover: 0xe1ebf5,
            bg_btn_secondary: 0xe8eff7,
            bg_btn_primary: 0x00539b,
            bg_btn_primary_hover: 0x0066bd,
            bg_btn_danger: 0xb91c1c,
            bg_btn_danger_hover: 0xdc2626,
            bg_warn_box: 0xfef3c7,
            bg_error_row: 0xfee2e2,
            border_subtle: 0xcbd7e6,
            border_warn: 0xd97706,
            border_error: 0xdc2626,
            text_primary: 0x0f1e33,
            text_secondary: 0x354a66,
            text_muted: 0x5c718c,
            text_accent: 0x00539b,
            text_on_accent: 0xffffff,
            text_warn: 0xb45309,
            text_success: 0x15803d,
            text_error: 0xb91c1c,
            overlay_scrim: 0x0f1e3380,
            canvas_active_stroke: 0x00539b,
            canvas_handle_fill: 0x00539b,
            canvas_handle_selected_ring: 0x0f1e33,
            canvas_forbidden_fill: 0xdc26261f,
            canvas_factory_dash: 0xdc2626b8,
            canvas_active_fill: 0x00539b28,
            canvas_factory_fill: 0x5c718c24,
            canvas_crosshair_active: 0x00539b55,
            canvas_crosshair_factory: 0x5c718c55,
            canvas_gridline: 0x94a8c266,
        }
    }

    /// ASUS Midnight Blue Ambience Dark palette.
    pub const fn dark() -> Self {
        Self {
            bg_root: 0x101722,
            bg_card: 0x182232,
            bg_card_alt: 0x131c29,
            bg_menu: 0x1c283b,
            bg_hover: 0x233249,
            bg_btn_secondary: 0x212f45,
            bg_btn_primary: 0x00539b,
            bg_btn_primary_hover: 0x0a6bc2,
            bg_btn_danger: 0xb91c1c,
            bg_btn_danger_hover: 0xdc2626,
            bg_warn_box: 0x2d2314,
            bg_error_row: 0x341a21,
            border_subtle: 0x2a3b55,
            border_warn: 0x92621a,
            border_error: 0xb91c1c,
            text_primary: 0xeef4fb,
            text_secondary: 0xb9c8dc,
            text_muted: 0x7f95b2,
            text_accent: 0x5aa9f5,
            text_on_accent: 0xffffff,
            text_warn: 0xfbbf24,
            text_success: 0x4ade80,
            text_error: 0xf87171,
            overlay_scrim: 0x000000b8,
            canvas_active_stroke: 0x3b93eb,
            canvas_handle_fill: 0x00539b,
            canvas_handle_selected_ring: 0xeef4fb,
            canvas_forbidden_fill: 0xb91c1c33,
            canvas_factory_dash: 0xf87171b3,
            canvas_active_fill: 0x00539b4d,
            canvas_factory_fill: 0x7f95b224,
            canvas_crosshair_active: 0x5aa9f555,
            canvas_crosshair_factory: 0x7f95b255,
            canvas_gridline: 0x31466699,
        }
    }

    /// Select the resolved palette for the given `ThemeMode` and `WindowAppearance`.
    pub fn for_mode(mode: ThemeMode, appearance: WindowAppearance) -> Self {
        match resolve_theme(mode, appearance) {
            ResolvedTheme::Light => Self::light(),
            ResolvedTheme::Dark => Self::dark(),
        }
    }
}
