//! Settings model, 8 theme palettes (Light/Dark x 4), window mode, interface size,
//! and Liquid Glass configuration.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "ダーク",
            Self::Light => "ライト",
            Self::System => "システム",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DarkPalette {
    #[default]
    Default,
    Midnight,
    Forest,
    Plum,
}

impl DarkPalette {
    pub const ALL: [Self; 4] = [Self::Default, Self::Midnight, Self::Forest, Self::Plum];

    pub fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Midnight => "midnight",
            Self::Forest => "forest",
            Self::Plum => "plum",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "標準",
            Self::Midnight => "ミッドナイト",
            Self::Forest => "フォレスト",
            Self::Plum => "プラム",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightPalette {
    #[default]
    Default,
    Mist,
    Sage,
    Lavender,
}

impl LightPalette {
    pub const ALL: [Self; 4] = [Self::Default, Self::Mist, Self::Sage, Self::Lavender];

    pub fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Mist => "mist",
            Self::Sage => "sage",
            Self::Lavender => "lavender",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "標準",
            Self::Mist => "ミスト",
            Self::Sage => "セージ",
            Self::Lavender => "ラベンダー",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindowMode {
    #[default]
    Expanded,
    Compact,
}

impl WindowMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Expanded => "拡張",
            Self::Compact => "コンパクト",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InterfaceSize {
    #[default]
    Standard,
    Medium,
    Large,
}

impl InterfaceSize {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Medium, Self::Large];

    pub fn scale(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Medium => 1.1,
            Self::Large => 1.2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "標準",
            Self::Medium => "中 (1.1×)",
            Self::Large => "大 (1.2×)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LiquidGlassQuality {
    #[default]
    High,
    Balanced,
    Reduced,
}

impl LiquidGlassQuality {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "高画質（8波長色収差・4×ベベルAA）",
            Self::Balanced => "標準（RGB色収差・ピラミッドぼかし）",
            Self::Reduced => "軽量（低負荷フロスト）",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FridaySettings {
    pub theme: ThemeMode,
    pub dark_palette: DarkPalette,
    pub light_palette: LightPalette,
    pub window_mode: WindowMode,
    pub interface_size: InterfaceSize,
    pub liquid_glass_enabled: bool,
    pub desktop_refraction_enabled: bool,
    pub glass_density: f32,      // 0..=100, default 50
    pub glass_refraction: f32,   // 0..=100, default 65
    pub glass_dispersion: f32,   // 0..=100, default 55
    pub glass_quality: LiquidGlassQuality,
    pub palette_hotkey: String,
    pub file_search_hotkey: String,
    pub clipboard_hotkey: String,
    pub snippet_hotkey: String,
    pub start_with_windows: bool,
    pub palette_draggable: bool,
    pub pop_to_root_seconds: u32,
    pub reduced_motion: bool,
    pub clipboard_enabled: bool,
    pub snippets_enabled: bool,
    pub notes_enabled: bool,
    pub tile_launcher_enabled: bool,
    pub tile_double_ctrl: bool,
    pub tile_auto_hide: bool,
    pub calculator_units: bool,
    pub calculator_grouping: bool,
    pub windows_settings_enabled: bool,
    pub system_actions_enabled: bool,
    pub system_actions_confirm: bool,
    pub window_management_enabled: bool,
    pub navigation_enabled: bool,
    pub ai_enabled: bool,
    pub shared_definitions_enabled: bool,
}

impl Default for FridaySettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            dark_palette: DarkPalette::Default,
            light_palette: LightPalette::Default,
            window_mode: WindowMode::Expanded,
            interface_size: InterfaceSize::Standard,
            liquid_glass_enabled: true,
            desktop_refraction_enabled: true,
            glass_density: 50.0,
            glass_refraction: 65.0,
            glass_dispersion: 55.0,
            glass_quality: LiquidGlassQuality::High,
            palette_hotkey: "Alt+Space".to_owned(),
            file_search_hotkey: String::new(),
            clipboard_hotkey: String::new(),
            snippet_hotkey: String::new(),
            start_with_windows: true,
            palette_draggable: false,
            pop_to_root_seconds: 15,
            reduced_motion: false,
            clipboard_enabled: true,
            snippets_enabled: true,
            notes_enabled: true,
            tile_launcher_enabled: true,
            tile_double_ctrl: false,
            tile_auto_hide: true,
            calculator_units: true,
            calculator_grouping: true,
            windows_settings_enabled: true,
            system_actions_enabled: true,
            system_actions_confirm: true,
            window_management_enabled: true,
            navigation_enabled: true,
            ai_enabled: true,
            shared_definitions_enabled: true,
        }
    }
}

impl FridaySettings {
    pub fn is_dark(&self, system_dark: bool) -> bool {
        match self.theme {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => system_dark,
        }
    }
}
