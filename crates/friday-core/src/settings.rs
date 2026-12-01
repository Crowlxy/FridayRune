//! Settings model, 8 theme palettes (Light/Dark x 4), window mode, interface size,
//! and Windows Acrylic / Opaque surface material configuration.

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
pub enum SurfaceMaterial {
    /// Windows 11 native Acrylic + HostBackdrop blur with subtle dark/light scrim.
    #[default]
    Acrylic,
    /// Clean opaque matte surface (no behind-window blur).
    Opaque,
}

impl SurfaceMaterial {
    pub const ALL: [Self; 2] = [Self::Acrylic, Self::Opaque];

    pub fn label(self) -> &'static str {
        match self {
            Self::Acrylic => "アクリル",
            Self::Opaque => "不透明",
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
    pub surface_material: SurfaceMaterial,
    /// Scrim & tint opacity for Acrylic backdrop (`0..=100`, default `52`).
    pub acrylic_opacity: f32,
    /// Luminosity opacity for Windows 11 Acrylic (`0..=100`, default `82`).
    pub acrylic_luminosity: f32,
    pub palette_hotkey: String,
    pub file_search_hotkey: String,
    pub clipboard_hotkey: String,
    pub snippet_hotkey: String,
    #[serde(default)]
    pub notes_hotkey: String,
    #[serde(default)]
    pub switcher_hotkey: String,
    #[serde(default)]
    pub tile_hotkey: String,
    pub start_with_windows: bool,
    pub palette_draggable: bool,
    pub pop_to_root_seconds: u32,
    pub reduced_motion: bool,
    pub clipboard_enabled: bool,
    #[serde(default = "default_clipboard_retention_days")]
    pub clipboard_retention_days: u32,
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
    #[serde(default = "default_window_gap")]
    pub window_gap: i32,
    pub navigation_enabled: bool,
    pub ai_enabled: bool,
    #[serde(default)]
    pub ai_default_provider: String,
    #[serde(default = "default_web_search_engine")]
    pub web_search_engine: String,
    pub shared_definitions_enabled: bool,
}

fn default_clipboard_retention_days() -> u32 {
    7
}

fn default_window_gap() -> i32 {
    8
}

fn default_web_search_engine() -> String {
    "Google".to_owned()
}

impl Default for FridaySettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            dark_palette: DarkPalette::Default,
            light_palette: LightPalette::Default,
            window_mode: WindowMode::Expanded,
            interface_size: InterfaceSize::Standard,
            surface_material: SurfaceMaterial::Acrylic,
            acrylic_opacity: 52.0,
            acrylic_luminosity: 82.0,
            palette_hotkey: "Alt+Space".to_owned(),
            file_search_hotkey: String::new(),
            clipboard_hotkey: String::new(),
            snippet_hotkey: String::new(),
            notes_hotkey: String::new(),
            switcher_hotkey: String::new(),
            tile_hotkey: String::new(),
            start_with_windows: true,
            palette_draggable: false,
            pop_to_root_seconds: 15,
            reduced_motion: false,
            clipboard_enabled: true,
            clipboard_retention_days: default_clipboard_retention_days(),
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
            window_gap: default_window_gap(),
            navigation_enabled: true,
            ai_enabled: true,
            ai_default_provider: String::new(),
            web_search_engine: default_web_search_engine(),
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
