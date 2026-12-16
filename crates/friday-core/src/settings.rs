//! Settings model, 8 theme palettes (Light/Dark x 4), window mode, interface size,
//! and Windows Acrylic / Opaque surface material configuration.

use serde::{Deserialize, Serialize};

/// C# `ClipboardSettings.DefaultMaxItems`.
pub const DEFAULT_CLIPBOARD_MAX_ITEMS: u32 = 1000;

fn default_clipboard_max_items() -> u32 {
    DEFAULT_CLIPBOARD_MAX_ITEMS
}

/// C# `ClipboardSettings.EffectiveMaxItems`: the limit clamped to 100 to 10,000.
pub fn effective_clipboard_max_items(max_items: u32) -> u32 {
    max_items.clamp(100, 10_000)
}

/// A clipboard row action (C# `ClipboardAction`), JSON `Paste` / `Copy` / `PastePlainText`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipboardAction {
    #[default]
    Paste,
    Copy,
    PastePlainText,
}

/// The keys of a clipboard row (C# `ClipboardChord`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardChord {
    Enter,
    CtrlEnter,
    CtrlShiftEnter,
}

impl ClipboardAction {
    pub const ALL: [Self; 3] = [Self::Paste, Self::Copy, Self::PastePlainText];

    /// `settings.json` value.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Paste => "Paste",
            Self::Copy => "Copy",
            Self::PastePlainText => "PastePlainText",
        }
    }

    /// Reads `settings.json` (any case); unknown values are `Paste`.
    pub fn parse(raw: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|a| a.key().eq_ignore_ascii_case(raw.trim()))
            .unwrap_or_default()
    }

    /// Settings label (C# `ClipboardActions.Title`).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Paste => "貼り付け",
            Self::Copy => "クリップボードにコピー",
            Self::PastePlainText => "プレーンテキストで貼り付け",
        }
    }

    /// Backend action id.
    pub const fn action_id(self) -> &'static str {
        match self {
            Self::Paste => "paste",
            Self::Copy => "copy-text",
            Self::PastePlainText => "paste_plain",
        }
    }

    /// The key that runs this action while Paste is the default.
    pub const fn own_chord(self) -> ClipboardChord {
        match self {
            Self::Copy => ClipboardChord::CtrlEnter,
            Self::PastePlainText => ClipboardChord::CtrlShiftEnter,
            Self::Paste => ClipboardChord::Enter,
        }
    }

    /// What `chord` does with `default` as the default (C# `ClipboardActions.Resolve`): the default
    /// takes Enter and Paste takes the key the default left free. For a row without plain text
    /// (an image) a plain-text default reads as Paste and the plain-text key does nothing.
    pub fn resolve(default: Self, chord: ClipboardChord, has_plain_text: bool) -> Option<Self> {
        let resolved = if default == Self::PastePlainText && !has_plain_text {
            Self::Paste
        } else {
            default
        };
        let action = if chord == ClipboardChord::Enter {
            resolved
        } else if chord == resolved.own_chord() {
            Self::Paste
        } else if chord == ClipboardChord::CtrlEnter {
            Self::Copy
        } else {
            Self::PastePlainText
        };
        (action != Self::PastePlainText || has_plain_text).then_some(action)
    }
}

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

/// Behavior of pressing Esc when the search box is empty (C# `EscapeKeyBehavior`, ADR-0012).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EscapeKeyBehavior {
    /// Step back one screen along the navigation stack, hiding only at the root.
    #[default]
    Ladder,
    /// Hide the palette immediately and reset state back to the Launcher root.
    CloseAndPopToRoot,
}

impl EscapeKeyBehavior {
    pub const ALL: [Self; 2] = [Self::Ladder, Self::CloseAndPopToRoot];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ladder => "前の画面に戻る",
            Self::CloseAndPopToRoot => "閉じて最初の画面に戻る",
        }
    }
}

/// Repeated window-snap cycle behavior (matching `Friday.Core.WindowManagement.CycleMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindowCycleMode {
    #[default]
    Off,
    Sizes,
    Displays,
}

impl WindowCycleMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Sizes, Self::Displays];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "なし",
            Self::Sizes => "½・⅓・⅔ を切り替える",
            Self::Displays => "ディスプレイを切り替える",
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
    pub notes_create_hotkey: String,
    #[serde(default)]
    pub notes_search_hotkey: String,
    #[serde(default)]
    pub notes_folder: String,
    #[serde(default = "default_note_task_inbox")]
    pub notes_task_inbox: String,
    #[serde(default = "default_true")]
    pub notes_render_markdown: bool,
    #[serde(default = "default_true")]
    pub notes_show_formatting_bar: bool,
    #[serde(default)]
    pub switcher_hotkey: String,
    #[serde(default)]
    pub switcher_app_hotkey: String,
    #[serde(default)]
    pub tile_hotkey: String,
    #[serde(default)]
    pub tasks_hotkey: String,
    #[serde(default)]
    pub ai_hotkey: String,
    pub start_with_windows: bool,
    pub palette_draggable: bool,
    pub pop_to_root_seconds: u32,
    #[serde(default)]
    pub escape_key_behavior: EscapeKeyBehavior,
    pub reduced_motion: bool,
    pub clipboard_enabled: bool,
    /// Skip copies from password managers (`clipboard.excludePasswords`, Friday (Rust) only).
    #[serde(default = "default_true")]
    pub clipboard_exclude_passwords: bool,
    #[serde(default = "default_clipboard_retention_days")]
    pub clipboard_retention_days: u32,
    /// What Enter does in Clipboard mode (`clipboard.defaultAction`); paste moves to the key
    /// the chosen action leaves free ([`ClipboardAction::resolve`]).
    #[serde(default)]
    pub clipboard_default_action: ClipboardAction,
    /// Executables whose copies are not recorded (`clipboard.excludedApps`, e.g. `KeePass.exe`).
    #[serde(default)]
    pub clipboard_excluded_apps: Vec<String>,
    /// Window title patterns (`*`, `?`) whose copies are not recorded
    /// (`clipboard.excludedWindowTitles`).
    #[serde(default)]
    pub clipboard_excluded_titles: Vec<String>,
    /// Most unpinned clips kept (`clipboard.maxItems`, 100 to 10,000).
    #[serde(default = "default_clipboard_max_items")]
    pub clipboard_max_items: u32,
    pub snippets_enabled: bool,
    /// `snippets.showInLauncher`: snippets (and their commands) in Launcher search.
    #[serde(default = "default_true")]
    pub snippets_show_in_launcher: bool,
    #[serde(default = "default_true")]
    pub snippets_global_expand: bool,
    pub notes_enabled: bool,
    pub tile_launcher_enabled: bool,
    pub tile_double_ctrl: bool,
    /// Open Tile Launcher when double-clicking empty desktop space via Win32 Raw Input (ADR-0170).
    #[serde(default = "default_true")]
    pub tile_desktop_double_click: bool,
    /// Open Tile Launcher centered around the cursor when triggered via Ctrl×2 (default true;
    /// desktop double-click always opens near the cursor).
    #[serde(default = "default_true")]
    pub tile_open_at_cursor: bool,
    pub tile_auto_hide: bool,
    pub calculator_units: bool,
    pub calculator_grouping: bool,
    pub windows_settings_enabled: bool,
    pub system_actions_enabled: bool,
    pub system_actions_confirm: bool,
    pub window_management_enabled: bool,
    #[serde(default = "default_true")]
    pub window_management_show_in_launcher: bool,
    #[serde(default)]
    pub window_management_hotkeys: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_window_gap")]
    pub window_gap: i32,
    #[serde(default)]
    pub window_cycle_mode: WindowCycleMode,
    pub navigation_enabled: bool,
    pub ai_enabled: bool,
    /// Main palette 「AI に聞く [Tab]」 pill and the Tab shortcut behind it (`ai.quickAskTab`).
    /// Off by default (DEC-0005 amended): Tab then does nothing in the Launcher.
    #[serde(default)]
    pub ai_quick_ask_tab: bool,
    #[serde(default)]
    pub ai_default_provider: String,
    #[serde(default = "default_web_search_engine")]
    pub web_search_engine: String,
    #[serde(default)]
    pub fallbacks_order: Vec<String>,
    #[serde(default)]
    pub fallbacks_disabled: Vec<String>,
    /// Browser for web searches and URL Quicklinks: a key under
    /// `SOFTWARE\Clients\StartMenuInternet` (C# `browser`). `None` is Windows' default.
    #[serde(default)]
    pub browser: Option<String>,
    /// App ids (`app:<shortcut>`, `store:<AUMID>`) left out of the launcher
    /// (C# `applications.hidden`).
    #[serde(default)]
    pub applications_hidden: Vec<String>,
    /// Extra search names per app id (C# `applications.aliases`).
    #[serde(default)]
    pub applications_aliases: std::collections::BTreeMap<String, Vec<String>>,
    pub shared_definitions_enabled: bool,
    /// Shared definition files with `commands` and `snippets` (C# `sharedDefinitionFiles`).
    #[serde(default)]
    pub shared_definition_files: Vec<String>,
    /// Check GitHub Releases for a newer version 30 s after start and every 4 h
    /// (C# `update.checkAutomatically`, default true).
    #[serde(default = "default_true")]
    pub update_check_automatically: bool,
}

fn default_true() -> bool {
    true
}

fn default_note_task_inbox() -> String {
    "タスク".into()
}

fn default_clipboard_retention_days() -> u32 {
    7
}

fn default_window_gap() -> i32 {
    0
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
            notes_create_hotkey: String::new(),
            notes_search_hotkey: String::new(),
            notes_folder: String::new(),
            notes_task_inbox: default_note_task_inbox(),
            notes_render_markdown: true,
            notes_show_formatting_bar: true,
            switcher_hotkey: String::new(),
            switcher_app_hotkey: String::new(),
            tile_hotkey: String::new(),
            tasks_hotkey: String::new(),
            ai_hotkey: String::new(),
            start_with_windows: true,
            palette_draggable: false,
            pop_to_root_seconds: 30,
            escape_key_behavior: EscapeKeyBehavior::Ladder,
            reduced_motion: false,
            clipboard_enabled: true,
            clipboard_exclude_passwords: true,
            clipboard_retention_days: default_clipboard_retention_days(),
            clipboard_default_action: ClipboardAction::Paste,
            clipboard_max_items: DEFAULT_CLIPBOARD_MAX_ITEMS,
            clipboard_excluded_apps: Vec::new(),
            clipboard_excluded_titles: Vec::new(),
            snippets_enabled: true,
            snippets_show_in_launcher: true,
            snippets_global_expand: true,
            notes_enabled: false,
            tile_launcher_enabled: true,
            tile_double_ctrl: false,
            tile_desktop_double_click: true,
            tile_open_at_cursor: true,
            tile_auto_hide: true,
            calculator_units: true,
            calculator_grouping: true,
            windows_settings_enabled: true,
            system_actions_enabled: true,
            system_actions_confirm: true,
            window_management_enabled: false,
            window_management_show_in_launcher: true,
            window_management_hotkeys: Default::default(),
            window_gap: default_window_gap(),
            window_cycle_mode: WindowCycleMode::Off,
            navigation_enabled: true,
            ai_enabled: true,
            ai_quick_ask_tab: false,
            ai_default_provider: String::new(),
            web_search_engine: default_web_search_engine(),
            fallbacks_order: Vec::new(),
            fallbacks_disabled: Vec::new(),
            browser: None,
            applications_hidden: Vec::new(),
            applications_aliases: Default::default(),
            shared_definitions_enabled: true,
            shared_definition_files: Vec::new(),
            update_check_automatically: true,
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

/// C# `ApplicationPreferences.ParseAliases`: names split at `,` or `、`, trimmed, empty ones and
/// repeats (ignoring ASCII case) dropped.
pub fn parse_app_aliases(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in text
        .split([',', '、'])
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod clipboard_action_tests {
    #[test]
    fn app_aliases_split_like_csharp() {
        assert_eq!(
            super::parse_app_aliases(" code, VS、vs ,, エディタ "),
            ["code", "VS", "エディタ"]
        );
        assert!(super::parse_app_aliases(" , ").is_empty());
    }

    use super::{ClipboardAction as A, ClipboardChord as C};

    #[test]
    fn resolves_keys_like_csharp_clipboard_actions() {
        assert_eq!(A::resolve(A::Paste, C::Enter, true), Some(A::Paste));
        assert_eq!(A::resolve(A::Paste, C::CtrlEnter, true), Some(A::Copy));
        assert_eq!(
            A::resolve(A::Paste, C::CtrlShiftEnter, true),
            Some(A::PastePlainText)
        );
        assert_eq!(A::resolve(A::Copy, C::Enter, true), Some(A::Copy));
        assert_eq!(A::resolve(A::Copy, C::CtrlEnter, true), Some(A::Paste));
        assert_eq!(
            A::resolve(A::PastePlainText, C::Enter, true),
            Some(A::PastePlainText)
        );
        assert_eq!(
            A::resolve(A::PastePlainText, C::CtrlShiftEnter, true),
            Some(A::Paste)
        );
        assert_eq!(
            A::resolve(A::PastePlainText, C::Enter, false),
            Some(A::Paste)
        );
        assert_eq!(A::resolve(A::Paste, C::CtrlShiftEnter, false), None);
        assert_eq!(A::parse("pasteplaintext"), A::PastePlainText);
        assert_eq!(A::parse("nonsense"), A::Paste);
    }
}
