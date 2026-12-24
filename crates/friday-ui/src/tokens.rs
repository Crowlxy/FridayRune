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
    /// Transparent vertical canvas headroom reserved only while the palette spring is in flight so
    /// expanding past 475px can overshoot organically instead of hitting a hard clip ceiling.
    pub const SPRING_OVERSHOOT_HEADROOM: f32 = 24.0;
    pub const HEADER_HEIGHT: f32 = 64.0;
    pub const FOOTER_HEIGHT: f32 = 40.0;
    pub const ROW_HEIGHT: f32 = 38.0;
    /// Space a keyboard-revealed row keeps from a list viewport's faded edge.
    pub const LIST_SCROLL_MARGIN: f32 = 16.0;
    pub const SECTION_HEADER_HEIGHT: f32 = 30.0;
    pub const FILE_LIST_WIDTH: f32 = 290.0;
    pub const CLIPBOARD_LIST_WIDTH: f32 = 290.0;
    pub const MENU_WIDTH: f32 = 320.0;
    pub const MENU_ROW_HEIGHT: f32 = 36.0;
    pub const SETTINGS_WIDTH: f32 = 900.0;
    pub const SETTINGS_HEIGHT: f32 = 700.0;
    pub const SETTINGS_SIDEBAR_WIDTH: f32 = 224.0;
    pub const SETTINGS_TITLEBAR_HEIGHT: f32 = 48.0;
    pub const NOTES_WIDTH: f32 = 560.0;
    pub const NOTES_HEIGHT: f32 = 400.0;
    pub const TILE_FIELD_HEIGHT: f32 = 28.0;
    pub const TILE_FIELD_INSET: f32 = 10.0;

    pub const RADIUS_WINDOW: f32 = 10.0;
    pub const RADIUS_DIALOG: f32 = 8.0;
    pub const RADIUS_CONTROL: f32 = 8.0;
    /// Fields, buttons and dropdowns on one line (28 px high).
    pub const RADIUS_CONTROL_FIELD: f32 = 7.0;
    pub const RADIUS_ROW: f32 = 6.0;
    pub const RADIUS_CARD: f32 = 10.0;
    pub const RADIUS_MENU: f32 = 10.0;
    pub const RADIUS_THUMB: f32 = 6.0;
    pub const RADIUS_HUD: f32 = 16.0;
    pub const RADIUS_KEYCAP: f32 = 3.5;
    /// Elevated popover / left menu: outer radius, inset, and concentric row radius (14 − 5 = 9).
    pub const RADIUS_POPOVER: f32 = 14.0;
    pub const POPOVER_INSET: f32 = 5.0;
    pub const RADIUS_POPOVER_ROW: f32 = RADIUS_POPOVER - POPOVER_INSET;
}

/// Friday typography helpers. UI text resolves to Windows DirectWrite system fonts
/// (`Segoe UI Variable Text` / `Yu Gothic UI`); `Friday Mono`, `Friday Symbols`, `Friday Cut` stay embedded.
pub mod typo {
    use super::*;

    pub fn search() -> TextStyle {
        TextStyle::new(20.0, 400.0).lh(26.0)
    }
    pub fn row_title() -> TextStyle {
        TextStyle::new(14.0, 500.0).lh(18.0)
    }
    /// Launcher / palette row and menu label. Regular weight: at 500, Japanese falls to the semibold
    /// face, every title reads bold, and the 600 search matches no longer stand out.
    pub fn list_title() -> TextStyle {
        TextStyle::new(14.0, 400.0).lh(18.0)
    }
    /// Group heading above palette rows and inside its menus.
    pub fn list_section() -> TextStyle {
        TextStyle::new(12.0, 600.0).lh(16.0)
    }
    /// Quiet metadata at the end of a palette row (kind, source note, snippet keyword).
    pub fn list_meta() -> TextStyle {
        TextStyle::new(12.0, 400.0).lh(16.0)
    }
    /// Previewed prose (see `palette::split::is_prose`).
    pub fn prose_preview() -> TextStyle {
        TextStyle::new(13.0, 400.0).lh(21.0)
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
    /// Name of the page at the top of its content.
    pub fn settings_title() -> TextStyle {
        TextStyle::new(22.0, 600.0).lh(30.0)
    }
    /// Heading of one section of a Settings page.
    pub fn settings_heading() -> TextStyle {
        TextStyle::new(13.0, 600.0).lh(18.0)
    }
    /// Settings sidebar row label (400: at 500, Japanese falls to the semibold face while Latin
    /// stays medium, and the two no longer match).
    pub fn sidebar_item() -> TextStyle {
        TextStyle::new(13.0, 400.0).lh(17.0)
    }
    pub fn sidebar_item_selected() -> TextStyle {
        TextStyle::new(13.0, 600.0).lh(17.0)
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
        TextStyle::new(15.0, 400.0).lh(24.0)
    }
    pub fn note_h1() -> TextStyle {
        TextStyle::new(24.0, 700.0).lh(30.0)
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
    /// Subtle 1px edge of the translucent / opaque window surface (same stop as `window_border`).
    pub panel_border: Color,
    /// Base color of the Acrylic scrim and material tint (calm near-black / near-white per palette).
    pub acrylic_tint: Color,
    /// High-opacity frosted scrim for elevated popovers, menus, Quick Look and dialogs.
    pub popover_scrim: Color,
    /// Crisp 1px edge of elevated popovers.
    pub popover_border: Color,
    /// Whether the OS can draw the behind-window Acrylic blur right now (set by `root_view` from
    /// `Cx`); `false` in headless renders or with Transparency effects off.
    pub acrylic_live: bool,
    /// The system asks apps to reduce transparency (Windows "Transparency effects" off). In-UI glass
    /// then turns into a near-opaque frosted slab (set by `window_theme` from `Cx`).
    pub reduce_transparency: bool,
    /// The system asks for more contrast (Windows contrast theme / increased contrast). In-UI glass
    /// then draws a stronger, continuous edge (set by `window_theme` from `Cx`).
    pub increase_contrast: bool,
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
                acrylic_tint,
            ) = match dark_palette {
                DarkPalette::Default => (
                    hex(0x202020),
                    rgba(0x22, 0x22, 0x24, 0.94),
                    rgba(0x1E, 0x1E, 0x1E, 0.92),
                    hex(0x1F1F1F),
                    hex(0x949494),
                    hex(0x1C1C1C),
                    hex(0x141418),
                ),
                DarkPalette::Midnight => (
                    hex(0x101C30),
                    rgba(0x12, 0x1E, 0x33, 0.95),
                    rgba(0x11, 0x1E, 0x34, 0.92),
                    hex(0x101B2E),
                    hex(0x8B98AF),
                    hex(0x101C30),
                    hex(0x0E1828),
                ),
                DarkPalette::Forest => (
                    hex(0x11211A),
                    rgba(0x13, 0x24, 0x1C, 0.95),
                    rgba(0x12, 0x24, 0x1C, 0.92),
                    hex(0x11201A),
                    hex(0x86A090),
                    hex(0x11211A),
                    hex(0x0F1C16),
                ),
                DarkPalette::Plum => (
                    hex(0x241530),
                    rgba(0x28, 0x17, 0x36, 0.95),
                    rgba(0x22, 0x13, 0x30, 0.92),
                    hex(0x21132B),
                    hex(0xA590AE),
                    hex(0x241530),
                    hex(0x1C1126),
                ),
            };
            Self {
                dark: true,
                surface_solid,
                menu_surface,
                dialog_surface,
                dialog_dimming: rgba(0, 0, 0, 0.42),
                preview_bg,
                // Clean white-alpha ink ramp: 0.94 / 0.62 / 0.40, selected pill 0.09, hover 0.05.
                text_primary: Color::WHITE.alpha(0.94),
                text_secondary: Color::WHITE.alpha(0.62),
                text_tertiary: Color::WHITE.alpha(0.40),
                text_match: Color::WHITE,
                text_match_rest: Color::WHITE.alpha(0.68),
                selection: Color::WHITE.alpha(0.09),
                row_hover: Color::WHITE.alpha(0.05),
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
                panel_border: Color::WHITE.alpha(0.16),
                acrylic_tint,
                popover_scrim: rgba(28, 28, 32, 0.90),
                popover_border: Color::WHITE.alpha(0.14),
                acrylic_live: false,
                reduce_transparency: false,
                increase_contrast: false,
            }
        } else {
            let (
                surface_solid,
                menu_surface,
                dialog_surface,
                preview_bg,
                neutral_accent,
                acrylic_tint,
            ) = match light_palette {
                LightPalette::Default => (
                    hex(0xF3F3F3),
                    rgba(0xF4, 0xF4, 0xF4, 0.94),
                    rgba(0xF2, 0xF2, 0xF2, 0.93),
                    hex(0xF9F9F9),
                    hex(0x767676),
                    hex(0xF8F8FC),
                ),
                LightPalette::Mist => (
                    hex(0xEBF1F8),
                    rgba(0xEA, 0xF1, 0xFA, 0.95),
                    rgba(0xEA, 0xF1, 0xF9, 0.93),
                    hex(0xF4F8FC),
                    hex(0x6A7B8F),
                    hex(0xF2F6FB),
                ),
                LightPalette::Sage => (
                    hex(0xEAF3EA),
                    rgba(0xEA, 0xF4, 0xEB, 0.95),
                    rgba(0xEA, 0xF4, 0xEA, 0.93),
                    hex(0xF4F9F4),
                    hex(0x667E6B),
                    hex(0xF2F8F2),
                ),
                LightPalette::Lavender => (
                    hex(0xF0EDF8),
                    rgba(0xF0, 0xEC, 0xFA, 0.95),
                    rgba(0xEF, 0xEB, 0xF8, 0.93),
                    hex(0xF8F6FC),
                    hex(0x7A7396),
                    hex(0xF6F3FC),
                ),
            };
            Self {
                dark: false,
                surface_solid,
                menu_surface,
                dialog_surface,
                dialog_dimming: rgba(0, 0, 0, 0.34),
                preview_bg,
                // Matched black-alpha ink ramp: 0.94 / 0.62 / 0.44 (tertiary +0.04 for contrast on light), pill 0.08, hover 0.045.
                text_primary: Color::BLACK.alpha(0.94),
                text_secondary: Color::BLACK.alpha(0.62),
                text_tertiary: Color::BLACK.alpha(0.44),
                text_match: Color::BLACK,
                text_match_rest: Color::BLACK.alpha(0.74),
                selection: Color::BLACK.alpha(0.08),
                row_hover: Color::BLACK.alpha(0.045),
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
                panel_border: Color::BLACK.alpha(0.14),
                acrylic_tint,
                popover_scrim: rgba(250, 250, 252, 0.94),
                popover_border: Color::BLACK.alpha(0.12),
                acrylic_live: false,
                reduce_transparency: false,
                increase_contrast: false,
            }
        }
    }
}

impl FridayTheme {
    /// Inks for the palette and Notes, where the quieter two steps carry information (kinds,
    /// property names, placeholders, counts): lifted until the tertiary step reaches about 4.5:1
    /// on the window surface.
    pub fn with_legible_inks(mut self) -> Self {
        if self.dark {
            self.text_secondary = Color::WHITE.alpha(0.66);
            self.text_tertiary = Color::WHITE.alpha(0.48);
        } else {
            self.text_secondary = Color::BLACK.alpha(0.68);
            self.text_tertiary = Color::BLACK.alpha(0.56);
        }
        self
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

/// Linear-space mix of two colours (`k = 0` → `a`, `k = 1` → `b`), alpha from `a`.
fn mix(a: Color, b: Color, k: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * k,
        g: a.g + (b.g - a.g) * k,
        b: a.b + (b.b - a.b) * k,
        a: a.a,
    }
}

/// Tone laid over the Settings window under its sidebar; the window's own material (Acrylic or the
/// palette's solid surface) stays the colour, so all 4 Dark + 4 Light palettes keep their hue.
pub fn sidebar_veil(t: &FridayTheme) -> Color {
    if t.dark {
        Color::BLACK.alpha(0.18)
    } else {
        Color::BLACK.alpha(0.03)
    }
}

/// The accent where it has to carry a state on its own (a switch that is on, the main button, the
/// ring of a chosen card): the palette's neutral accent pushed towards the ink. Never blue
/// (ADR-0149).
pub fn accent_ink(t: &FridayTheme) -> Color {
    if t.dark {
        mix(t.neutral_accent, Color::WHITE, 0.68)
    } else {
        mix(t.neutral_accent, Color::BLACK, 0.82)
    }
}

/// Text and marks on [`accent_ink`].
pub fn on_accent_ink(t: &FridayTheme) -> Color {
    if t.dark {
        mix(t.surface_solid, Color::BLACK, 0.4)
    } else {
        Color::WHITE
    }
}

/// Settings card plane: a calm lift in Dark, a near-white sheet in Light (System Settings style).
pub fn settings_card_fill(t: &FridayTheme) -> Color {
    if t.dark {
        t.card_fill
    } else {
        Color::WHITE.alpha(0.78)
    }
}

/// Recessed well under segmented tracks, search fields, sliders and shortcut fields.
pub fn recessed_fill(t: &FridayTheme) -> Color {
    if t.dark {
        Color::BLACK.alpha(0.24)
    } else {
        Color::BLACK.alpha(0.055)
    }
}

/// Raised control face (active segment, combo, stepper buttons) and its crisp 1px edge.
pub fn raised_fill(t: &FridayTheme) -> Color {
    if t.dark {
        Color::WHITE.alpha(0.15)
    } else {
        Color::WHITE
    }
}

pub fn raised_stroke(t: &FridayTheme) -> Color {
    if t.dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::BLACK.alpha(0.10)
    }
}

/// Warning-strip amber tuned per theme (`WarningBrush` text on a 14% tint).
pub fn warning_text(t: &FridayTheme) -> Color {
    if t.dark { hex(0xFFB547) } else { hex(0x9A5B00) }
}
