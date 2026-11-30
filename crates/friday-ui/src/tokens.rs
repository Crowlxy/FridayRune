//! Friday Design System tokens (1:1 parity with `Friday/src/Friday.App/Ui/Theme.xaml` & `Palettes.xaml`).
//!
//! Preserves Friday's exact alpha-step hierarchy, 8 theme palettes (Dark/Light x 4),
//! neutral adaptive accent rule (ADR-0149), tile tones (ADR-0107), typography, and dimensions.

use friday_core::models::TileTone;
use friday_core::settings::{DarkPalette, LightPalette};
use rune::{Color, Family, TextStyle};

/// Exact layout dimensions from Friday `Theme.xaml` / `DESIGN.md`.
pub mod dim {
    pub const PANEL_WIDTH: f32 = 750.0;
    pub const PANEL_HEIGHT: f32 = 475.0;
    pub const PANEL_COMPACT_HEIGHT: f32 = 64.0;
    pub const HEADER_HEIGHT: f32 = 64.0;
    pub const FOOTER_HEIGHT: f32 = 40.0;
    pub const ROW_HEIGHT: f32 = 38.0;
    pub const SECTION_HEADER_HEIGHT: f32 = 30.0;
    pub const FILE_LIST_WIDTH: f32 = 290.0;
    pub const CLIPBOARD_LIST_WIDTH: f32 = 290.0;
    pub const MENU_WIDTH: f32 = 320.0;
    pub const MENU_ROW_HEIGHT: f32 = 36.0;
    pub const SETTINGS_WIDTH: f32 = 900.0;
    pub const SETTINGS_HEIGHT: f32 = 700.0;
    pub const SETTINGS_SIDEBAR_WIDTH: f32 = 236.0;
    pub const SETTINGS_TITLEBAR_HEIGHT: f32 = 48.0;
    pub const NOTES_WIDTH: f32 = 560.0;
    pub const NOTES_HEIGHT: f32 = 400.0;
    pub const TILE_WINDOW_WIDTH: f32 = 720.0;
    pub const TILE_WINDOW_HEIGHT: f32 = 560.0;

    pub const RADIUS_WINDOW: f32 = 10.0;
    pub const RADIUS_DIALOG: f32 = 8.0;
    pub const RADIUS_CONTROL: f32 = 8.0;
    pub const RADIUS_ROW: f32 = 6.0;
    pub const RADIUS_CARD: f32 = 10.0;
    pub const RADIUS_MENU: f32 = 10.0;
    pub const RADIUS_THUMB: f32 = 6.0;
    pub const RADIUS_HUD: f32 = 16.0;
    pub const RADIUS_KEYCAP: f32 = 3.5;
}

/// Friday typography helpers bound to embedded `Friday Sans UI`, `Friday Mono`, `Friday Symbols`, and `Friday Cut`.
pub mod typo {
    use super::*;

    pub fn search() -> TextStyle {
        TextStyle::new(20.0, 400.0).lh(26.0)
    }
    pub fn row_title() -> TextStyle {
        TextStyle::new(14.0, 500.0).lh(18.0)
    }
    pub fn row_title_bold() -> TextStyle {
        TextStyle::new(14.0, 600.0).lh(18.0)
    }
    pub fn row_subtitle() -> TextStyle {
        TextStyle::new(13.0, 400.0).lh(17.0)
    }
    pub fn section_header() -> TextStyle {
        TextStyle::new(12.0, 500.0).lh(16.0)
    }
    pub fn settings_section() -> TextStyle {
        TextStyle::new(12.0, 600.0).lh(16.0)
    }
    pub fn settings_title() -> TextStyle {
        TextStyle::new(15.0, 700.0).lh(20.0)
    }
    pub fn subtitle() -> TextStyle {
        TextStyle::new(12.0, 400.0).lh(16.0)
    }
    pub fn keycap() -> TextStyle {
        TextStyle::new(11.0, 500.0).lh(13.0)
    }
    pub fn badge() -> TextStyle {
        TextStyle::new(11.0, 500.0).lh(14.0)
    }
    pub fn calc_value() -> TextStyle {
        TextStyle::new(22.0, 600.0).lh(28.0)
    }
    pub fn preview_info() -> TextStyle {
        TextStyle::new(11.0, 400.0).lh(15.0)
    }
    pub fn mono_preview() -> TextStyle {
        TextStyle::new(12.0, 400.0).family(Family::Mono).lh(18.0)
    }
    pub fn note_body() -> TextStyle {
        TextStyle::new(15.0, 400.0).lh(22.0)
    }
    pub fn note_h1() -> TextStyle {
        TextStyle::new(24.0, 700.0).lh(30.0)
    }
    pub fn tile_name() -> TextStyle {
        TextStyle::new(11.0, 500.0).lh(14.0)
    }
    pub fn row_trailing() -> TextStyle {
        TextStyle::new(13.0, 400.0).lh(17.0)
    }
    pub fn settings_row_title() -> TextStyle {
        TextStyle::new(14.0, 400.0).lh(19.0)
    }
    pub fn settings_feature_title() -> TextStyle {
        TextStyle::new(14.0, 600.0).lh(19.0)
    }
    /// AI answer Markdown headings (DESIGN §6: 18 / 16 / 14 bold).
    pub fn md_heading(level: usize) -> TextStyle {
        match level {
            1 => TextStyle::new(18.0, 700.0).lh(25.0),
            2 => TextStyle::new(16.0, 700.0).lh(22.0),
            _ => TextStyle::new(14.0, 700.0).lh(20.0),
        }
    }
    pub fn ai_answer() -> TextStyle {
        TextStyle::new(14.0, 400.0).lh(21.0)
    }
    pub fn ai_question() -> TextStyle {
        TextStyle::new(13.0, 400.0).lh(19.0)
    }
    pub fn mono13() -> TextStyle {
        TextStyle::new(13.0, 400.0).family(Family::Mono).lh(19.0)
    }
    /// `Friday Cut` brand face — ASCII only (DESIGN §8).
    pub fn brand(px: f32) -> TextStyle {
        TextStyle::new(px, 400.0)
            .family(Family::Named("Friday Cut"))
            .lh(px + 4.0)
    }
    pub fn glyph(px: f32) -> TextStyle {
        let fam = match px as u32 {
            0..=12 => "Friday Symbols 12, Friday Symbols 16, Friday Symbols 24",
            13..=16 => "Friday Symbols 16, Friday Symbols 24, Friday Symbols 20",
            17..=20 => "Friday Symbols 20, Friday Symbols 24, Friday Symbols 16",
            21..=24 => "Friday Symbols 24, Friday Symbols 20, Friday Symbols 16",
            _ => "Friday Symbols 32, Friday Symbols 24",
        };
        TextStyle::new(px, 400.0).family(Family::Named(fam)).lh(px)
    }
}

#[inline]
fn srgb_u8_to_linear(v: u8) -> f32 {
    let x = f32::from(v) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color {
        r: srgb_u8_to_linear(r),
        g: srgb_u8_to_linear(g),
        b: srgb_u8_to_linear(b),
        a,
    }
}

pub fn hex(v: u32) -> Color {
    rgba(
        ((v >> 16) & 0xFF) as u8,
        ((v >> 8) & 0xFF) as u8,
        (v & 0xFF) as u8,
        1.0,
    )
}

/// Fixed semantic colors (theme-invariant per `DESIGN.md`, linear sRGB).
pub mod fixed {
    use super::*;
    // #3B82F6
    pub const PRIMARY_ACTION: Color = Color {
        r: 0.043735,
        g: 0.223228,
        b: 0.921582,
        a: 1.0,
    };
    // #FF453A
    pub const DESTRUCTIVE: Color = Color {
        r: 1.0,
        g: 0.059511,
        b: 0.042311,
        a: 1.0,
    };
    // #30D158
    pub const SUCCESS: Color = Color {
        r: 0.029557,
        g: 0.637597,
        b: 0.097587,
        a: 1.0,
    };
    // #FF9F0A
    pub const WARNING: Color = Color {
        r: 1.0,
        g: 0.346704,
        b: 0.003035,
        a: 1.0,
    };
    // #D4645C
    pub const PIN_RED: Color = Color {
        r: 0.658375,
        g: 0.127438,
        b: 0.107023,
        a: 1.0,
    };
    // #F5C242
    pub const FOLDER_YELLOW: Color = Color {
        r: 0.913099,
        g: 0.539480,
        b: 0.054480,
        a: 1.0,
    };
    pub const TILE_GLYPH: Color = Color::WHITE;
}

pub fn tile_tone_color(tone: TileTone) -> Color {
    match tone {
        TileTone::Slate => hex(0x5F6B7A),
        TileTone::Ink => hex(0x3F4650),
        TileTone::Blue => hex(0x2F6FED),
        TileTone::Teal => hex(0x0F8A9D),
        TileTone::Green => hex(0x1E8E5A),
        TileTone::Amber => hex(0xB7791F),
        TileTone::Orange => hex(0xD9690F),
        TileTone::Red => hex(0xD93A3A),
        TileTone::Purple => hex(0x7A4FD6),
    }
}

/// Resolved window-scoped theme tokens (NEVER pulled from global OS theme blindly — prevents 2026-09-24 bug).
#[derive(Clone, Copy, Debug)]
pub struct FridayTheme {
    pub dark: bool,
    pub surface_solid: Color,
    pub menu_surface: Color,
    pub dialog_surface: Color,
    pub dialog_dimming: Color,
    pub preview_bg: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub text_match: Color,
    pub text_match_rest: Color,
    pub selection: Color,
    pub row_hover: Color,
    pub separator: Color,
    pub control_surface: Color,
    pub outline: Color,
    pub card_fill: Color,
    pub card_stroke: Color,
    pub keycap_bg: Color,
    pub neutral_accent: Color,
    pub on_neutral_accent: Color,
    pub skeleton_bar: Color,
    pub skeleton_stage: Color,
    pub content_match: Color,
    pub content_active_match: Color,
    pub window_border: Color,
}

impl FridayTheme {
    pub fn resolve(dark: bool, dark_palette: DarkPalette, light_palette: LightPalette) -> Self {
        if dark {
            let (
                surface_solid,
                menu_surface,
                dialog_surface,
                preview_bg,
                neutral_accent,
                on_neutral,
            ) = match dark_palette {
                DarkPalette::Default => (
                    hex(0x202020),
                    rgba(0x22, 0x22, 0x24, 0.94),
                    rgba(0x1E, 0x1E, 0x1E, 0.92),
                    hex(0x1F1F1F),
                    hex(0x949494),
                    hex(0x1C1C1C),
                ),
                DarkPalette::Midnight => (
                    hex(0x101C30),
                    rgba(0x12, 0x1E, 0x33, 0.95),
                    rgba(0x11, 0x1E, 0x34, 0.92),
                    hex(0x101B2E),
                    hex(0x8B98AF),
                    hex(0x101C30),
                ),
                DarkPalette::Forest => (
                    hex(0x11211A),
                    rgba(0x13, 0x24, 0x1C, 0.95),
                    rgba(0x12, 0x24, 0x1C, 0.92),
                    hex(0x11201A),
                    hex(0x86A090),
                    hex(0x11211A),
                ),
                DarkPalette::Plum => (
                    hex(0x241530),
                    rgba(0x28, 0x17, 0x36, 0.95),
                    rgba(0x22, 0x13, 0x30, 0.92),
                    hex(0x21132B),
                    hex(0xA590AE),
                    hex(0x241530),
                ),
            };
            Self {
                dark: true,
                surface_solid,
                menu_surface,
                dialog_surface,
                dialog_dimming: rgba(0, 0, 0, 0.42),
                preview_bg,
                text_primary: Color::WHITE.alpha(0.92),
                text_secondary: Color::WHITE.alpha(0.62),
                text_tertiary: Color::WHITE.alpha(0.46), // Slight boost over glass for AA resilience
                text_match: Color::WHITE,
                text_match_rest: Color::WHITE.alpha(0.68),
                selection: Color::WHITE.alpha(0.11),
                row_hover: Color::WHITE.alpha(0.06),
                separator: Color::WHITE.alpha(0.11),
                control_surface: Color::WHITE.alpha(0.10),
                outline: Color::WHITE.alpha(0.20),
                card_fill: Color::WHITE.alpha(0.055),
                card_stroke: Color::WHITE.alpha(0.12),
                keycap_bg: Color::WHITE.alpha(0.09),
                neutral_accent,
                on_neutral_accent: on_neutral,
                skeleton_bar: Color::WHITE.alpha(0.28),
                skeleton_stage: Color::WHITE.alpha(0.14),
                content_match: rgba(0x3B, 0x82, 0xF6, 0.40),
                content_active_match: rgba(0x3B, 0x82, 0xF6, 0.80),
                window_border: Color::WHITE.alpha(0.16),
            }
        } else {
            let (surface_solid, menu_surface, dialog_surface, preview_bg, neutral_accent, sel, hov) =
                match light_palette {
                    LightPalette::Default => (
                        hex(0xF3F3F3),
                        rgba(0xF4, 0xF4, 0xF4, 0.94),
                        rgba(0xF2, 0xF2, 0xF2, 0.93),
                        hex(0xF9F9F9),
                        hex(0x767676),
                        Color::BLACK.alpha(0.14),
                        Color::BLACK.alpha(0.075),
                    ),
                    LightPalette::Mist => (
                        hex(0xEBF1F8),
                        rgba(0xEA, 0xF1, 0xFA, 0.95),
                        rgba(0xEA, 0xF1, 0xF9, 0.93),
                        hex(0xF4F8FC),
                        hex(0x6A7B8F),
                        Color::BLACK.alpha(0.09),
                        Color::BLACK.alpha(0.045),
                    ),
                    LightPalette::Sage => (
                        hex(0xEAF3EA),
                        rgba(0xEA, 0xF4, 0xEB, 0.95),
                        rgba(0xEA, 0xF4, 0xEA, 0.93),
                        hex(0xF4F9F4),
                        hex(0x667E6B),
                        Color::BLACK.alpha(0.09),
                        Color::BLACK.alpha(0.045),
                    ),
                    LightPalette::Lavender => (
                        hex(0xF0EDF8),
                        rgba(0xF0, 0xEC, 0xFA, 0.95),
                        rgba(0xEF, 0xEB, 0xF8, 0.93),
                        hex(0xF8F6FC),
                        hex(0x7A7396),
                        Color::BLACK.alpha(0.09),
                        Color::BLACK.alpha(0.045),
                    ),
                };
            Self {
                dark: false,
                surface_solid,
                menu_surface,
                dialog_surface,
                dialog_dimming: rgba(0, 0, 0, 0.34),
                preview_bg,
                text_primary: Color::BLACK.alpha(0.94),
                text_secondary: Color::BLACK.alpha(0.68),
                text_tertiary: Color::BLACK.alpha(0.52),
                text_match: Color::BLACK,
                text_match_rest: Color::BLACK.alpha(0.74),
                selection: sel,
                row_hover: hov,
                separator: Color::BLACK.alpha(0.12),
                control_surface: Color::BLACK.alpha(0.08),
                outline: Color::BLACK.alpha(0.18),
                card_fill: Color::BLACK.alpha(0.045),
                card_stroke: Color::BLACK.alpha(0.11),
                keycap_bg: Color::BLACK.alpha(0.08),
                neutral_accent,
                on_neutral_accent: Color::WHITE,
                skeleton_bar: Color::BLACK.alpha(0.22),
                skeleton_stage: Color::BLACK.alpha(0.12),
                content_match: rgba(0x3B, 0x82, 0xF6, 0.30),
                content_active_match: rgba(0x3B, 0x82, 0xF6, 0.60),
                window_border: Color::BLACK.alpha(0.14),
            }
        }
    }
}

/// Window-mode thumbnail wallpaper hues (`WindowModeHueA/B/C`, Theme.xaml / Palettes.xaml).
pub fn window_mode_hues(
    dark: bool,
    dark_palette: DarkPalette,
    light_palette: LightPalette,
) -> [Color; 3] {
    let v: [u32; 3] = if dark {
        match dark_palette {
            DarkPalette::Default => [0x6C4DFF, 0x1FA8E0, 0xE04A9B],
            DarkPalette::Midnight => [0x2F5FF0, 0x22A8E8, 0x6B5CF0],
            DarkPalette::Forest => [0x1FB47A, 0x6CC84A, 0x22B7B0],
            DarkPalette::Plum => [0xB03CD0, 0xE0508F, 0x6A4CE8],
        }
    } else {
        match light_palette {
            LightPalette::Default => [0x6F8CFF, 0x4FC3E8, 0xFF9CC4],
            LightPalette::Mist => [0x5B8FE8, 0x6FC4EE, 0x8FA0F0],
            LightPalette::Sage => [0x4DB083, 0x8CCB7A, 0x52BFB0],
            LightPalette::Lavender => [0x8A6FE6, 0xB48CF0, 0xE08FD8],
        }
    };
    [hex(v[0]), hex(v[1]), hex(v[2])]
}

/// Warning-strip amber tuned per theme (`WarningBrush` text on a 14% tint).
pub fn warning_text(t: &FridayTheme) -> Color {
    if t.dark { hex(0xFFB547) } else { hex(0x9A5B00) }
}
