//! Safe, schema-preserving atomic persistence for Friday's roaming & local files:
//! - `settings.json` (preserves all unknown keys from Old Friday)
//! - `tiles.json` (PascalCase `Pages`/`Slots` compatible with Old Friday)
//! - `palette-positions.json` (local per-monitor DIP offsets)
//! - `notes/*.md` (+ live Markdown checkbox `- [ ]` / `- [x]` task scanning & toggling)
//! - `snippets.json`
//! - `usage.json` & `learning.json` (direct `friday_search` format)

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use friday_core::models::{
    ItemId, NoteDocument, SnippetEntry, TaskEntry, TileSize, TileSlot, TileTab,
};
use friday_core::placement::PalettePosition;
use friday_core::settings::{
    ClipboardAction, DarkPalette, EscapeKeyBehavior, FridaySettings, InterfaceSize, LightPalette,
    SurfaceMaterial, ThemeMode, WindowCycleMode, WindowMode,
};
use friday_search::index::UsageRecord;
use friday_search::learning::LearningRecord;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ai::AiConfig;
use crate::catalog::{icon_for_path, parse_placeholders};
use crate::paths::{FridayPaths, format_relative_time, now_unix, write_atomic};

/// Registered folder entry read from `settings.json`.
#[derive(Clone, Debug)]
pub struct RegisteredFolder {
    pub path: String,
    pub max_depth: usize,
}

/// Quicklink entry read from `settings.json`.
#[derive(Clone, Debug)]
pub struct QuicklinkConfig {
    pub id: String,
    pub enabled: bool,
    pub name: String,
    pub path: String,
    pub alias: String,
}

/// Custom command entry read from `settings.json`.
#[derive(Clone, Debug)]
pub struct CommandConfig {
    pub id: String,
    pub enabled: bool,
    pub name: String,
    pub command: String,
    pub args: Option<String>,
    pub working_directory: Option<String>,
    pub alias: String,
}

/// Loaded `settings.json` with preserved raw JSON map so saving never drops Old Friday fields.
#[derive(Clone, Debug)]
pub struct LoadedSettings {
    pub settings: FridaySettings,
    pub raw: Map<String, Value>,
    pub parse_failed: bool,
    pub path: PathBuf,
    pub created: bool,
    pub warning: Option<String>,
    pub registered_folders: Vec<RegisteredFolder>,
    pub quicklinks: Vec<QuicklinkConfig>,
    pub commands: Vec<CommandConfig>,
    pub web_search_engine: String,
    pub web_search_custom_url: Option<String>,
    pub window_gap: i32,
    pub ai: AiConfig,
}

impl LoadedSettings {
    pub fn load(paths: &FridayPaths) -> Self {
        let path = paths.settings_json();
        let loaded = match fs::read_to_string(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut defaults = Self::first_run_defaults(paths, &path);
                match create_settings(&path, &defaults.raw) {
                    Ok(()) => {
                        defaults.created = true;
                        return defaults;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        fs::read_to_string(&path)
                    }
                    Err(error) => {
                        let warning = format!("設定ファイルを作成できません: {error}");
                        crate::log_warn!("Friday: {warning}");
                        defaults.warning = Some(warning);
                        return defaults;
                    }
                }
            }
            result => result,
        };
        match loaded {
            Ok(text) => Self::from_disk_text(&path, &text),
            Err(error) => {
                let mut failed = Self::load_failed(error);
                failed.path = path;
                failed
            }
        }
    }

    /// Parses and validates the contents from one read of the settings file.
    pub(crate) fn from_disk_text(path: &Path, text: &str) -> Self {
        let mut loaded =
            match serde_json::from_str::<Map<String, Value>>(text.trim_start_matches('\u{FEFF}')) {
                Ok(raw) => match settings_type_error(&raw) {
                    Some(error) => {
                        let mut failed = Self::load_failed(error);
                        failed.raw = raw;
                        failed
                    }
                    None => Self::from_raw(raw, false),
                },
                Err(error) => Self::load_failed(error),
            };
        loaded.path = path.to_owned();
        loaded
    }

    fn first_run_defaults(paths: &FridayPaths, path: &Path) -> Self {
        let folders: Vec<_> = paths
            .home
            .iter()
            .filter(|home| !home.as_os_str().is_empty())
            .map(|home| serde_json::json!({"path": home.to_string_lossy(), "maxDepth": 6}))
            .collect();
        let raw = serde_json::json!({
            "registeredFolders": folders,
            "quicklinks": [{
                "name": "Friday 設定ファイル", "path": path.to_string_lossy(), "alias": "settings"
            }],
            "commands": [],
            "sharedDefinitionFiles": [],
            // C# `CreateDefault` values where the Rust defaults differ (audit M27, DEC-0031). The
            // background material and `startWithWindows` keep the Rust defaults (DEC-0005; C# setup
            // turns start-up on by default).
            "theme": "System",
            "acrylicDensity": 50,
            "snippets": {"enabled": false},
            "calculator": {"thousandsSeparator": false},
            "ai": {"enabled": false},
        });
        let mut defaults =
            Self::from_raw(serde_json::from_value(raw).expect("settings object"), false);
        defaults.path = path.to_owned();
        defaults.apply_to_raw(&defaults.settings.clone());
        defaults
    }

    fn load_failed(error: impl std::fmt::Display) -> Self {
        let warning = format!("設定ファイルを読めないため既定値を使用します: {error}");
        crate::log_warn!("Friday: {warning}");
        let mut defaults = Self::from_raw(Map::new(), true);
        defaults.warning = Some(warning);
        defaults
    }

    fn from_raw(raw: Map<String, Value>, parse_failed: bool) -> Self {
        let mut s = FridaySettings::default();
        if let Some(theme) = raw.get("theme").and_then(Value::as_str) {
            s.theme = match theme.to_ascii_lowercase().as_str() {
                "light" => ThemeMode::Light,
                "system" => ThemeMode::System,
                _ => ThemeMode::Dark,
            };
        }
        if let Some(dp) = raw.get("darkPalette").and_then(Value::as_str) {
            s.dark_palette = match dp.to_ascii_lowercase().as_str() {
                "midnight" => DarkPalette::Midnight,
                "forest" => DarkPalette::Forest,
                "plum" => DarkPalette::Plum,
                _ => DarkPalette::Default,
            };
        }
        if let Some(lp) = raw.get("lightPalette").and_then(Value::as_str) {
            s.light_palette = match lp.to_ascii_lowercase().as_str() {
                "mist" => LightPalette::Mist,
                "sage" => LightPalette::Sage,
                "lavender" => LightPalette::Lavender,
                _ => LightPalette::Default,
            };
        }
        if let Some(wm) = raw.get("windowMode").and_then(Value::as_str) {
            s.window_mode = if wm.eq_ignore_ascii_case("compact") {
                WindowMode::Compact
            } else {
                WindowMode::Expanded
            };
        }
        if let Some(sz) = raw.get("interfaceSize").and_then(Value::as_str) {
            s.interface_size = match sz.to_ascii_lowercase().as_str() {
                // Old Friday writes "Standard" (1.0x), "Large" (1.1x), "Larger" (1.2x).
                // Legacy Rust builds wrote "Medium" for 1.1x; accept both cleanly.
                "large" | "medium" => InterfaceSize::Medium,
                "larger" => InterfaceSize::Large,
                _ => InterfaceSize::Standard,
            };
        }
        if let Some(acrylic) = raw.get("acrylicEnabled").and_then(Value::as_bool) {
            s.surface_material = if acrylic {
                SurfaceMaterial::Acrylic
            } else {
                SurfaceMaterial::Opaque
            };
        }
        if let Some(density) = raw.get("acrylicDensity").and_then(Value::as_f64) {
            s.acrylic_opacity = (density as f32).clamp(0.0, 100.0);
        }
        if let Some(lum) = raw.get("acrylicLuminosity").and_then(Value::as_f64) {
            s.acrylic_luminosity = (lum as f32).clamp(0.0, 100.0);
        }
        if let Some(hk) = ["hotkey", "PaletteHotkey", "paletteHotkey", "palette_hotkey"]
            .into_iter()
            .filter_map(|key| raw.get(key).and_then(Value::as_str))
            .map(str::trim)
            .find(|hotkey| !hotkey.is_empty())
        {
            s.palette_hotkey = hk.to_owned();
        }
        if let Some(hk) = raw.get("fileSearchHotkey").and_then(Value::as_str) {
            s.file_search_hotkey = hk.to_owned();
        }
        if let Some(hk) = raw.get("clipboardHotkey").and_then(Value::as_str) {
            s.clipboard_hotkey = hk.to_owned();
        }
        if let Some(hk) = raw.get("snippetHotkey").and_then(Value::as_str) {
            s.snippet_hotkey = hk.to_owned();
        }
        if let Some(hk) = nested_str(&raw, "notes", "hotkey") {
            s.notes_hotkey = hk;
        }
        s.notes_create_hotkey = nested_str(&raw, "notes", "createHotkey").unwrap_or_default();
        s.notes_search_hotkey = nested_str(&raw, "notes", "searchHotkey").unwrap_or_default();
        s.notes_render_markdown = nested_bool(&raw, "notes", "renderMarkdown").unwrap_or(true);
        s.notes_show_formatting_bar =
            nested_bool(&raw, "notes", "showFormattingBar").unwrap_or(true);
        if let Some(value) =
            nested_str(&raw, "notes", "taskInbox").filter(|value| !value.is_empty())
        {
            s.notes_task_inbox = value;
        }
        if let Some(hk) = nested_str(&raw, "navigation", "switchWindowsHotkey") {
            s.switcher_hotkey = hk;
        }
        if let Some(hk) = nested_str(&raw, "tileLauncher", "hotkey") {
            s.tile_hotkey = hk;
        }
        if let Some(days) = raw
            .get("clipboard")
            .and_then(|v| v.get("retentionDays"))
            .and_then(Value::as_u64)
        {
            s.clipboard_retention_days = days.min(3650) as u32;
        }
        if let Some(b) = raw.get("startWithWindows").and_then(Value::as_bool) {
            s.start_with_windows = b;
        }
        if let Some(b) = nested_bool(&raw, "update", "checkAutomatically") {
            s.update_check_automatically = b;
        }
        if let Some(b) = raw.get("paletteDraggable").and_then(Value::as_bool) {
            s.palette_draggable = b;
        }
        if let Some(sec) = raw.get("popToRootSeconds").and_then(Value::as_u64) {
            s.pop_to_root_seconds = sec as u32;
        }
        if let Some(esc) = raw.get("escapeKeyBehavior").and_then(Value::as_str) {
            s.escape_key_behavior = if esc.eq_ignore_ascii_case("closeandpoptoroot") {
                EscapeKeyBehavior::CloseAndPopToRoot
            } else {
                EscapeKeyBehavior::Ladder
            };
        }
        if let Some(b) = raw.get("reducedMotion").and_then(Value::as_bool) {
            s.reduced_motion = b;
        }
        if let Some(b) = nested_bool(&raw, "clipboard", "enabled") {
            s.clipboard_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "clipboard", "excludePasswords") {
            s.clipboard_exclude_passwords = b;
        }
        if let Some(b) = nested_bool(&raw, "snippets", "enabled") {
            s.snippets_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "snippets", "showInLauncher") {
            s.snippets_show_in_launcher = b;
        }
        if let Some(b) = nested_bool(&raw, "notes", "enabled") {
            s.notes_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "tileLauncher", "enabled") {
            s.tile_launcher_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "tileLauncher", "doubleControl") {
            s.tile_double_ctrl = b;
        }
        if let Some(b) = nested_bool(&raw, "tileLauncher", "desktopDoubleClick") {
            s.tile_desktop_double_click = b;
        }
        if let Some(b) = nested_bool(&raw, "tileLauncher", "openAtCursor") {
            s.tile_open_at_cursor = b;
        }
        if let Some(b) = nested_bool(&raw, "tileLauncher", "hideOnMouseLeave") {
            s.tile_auto_hide = b;
        }
        if let Some(b) = nested_bool(&raw, "calculator", "unitConversion") {
            s.calculator_units = b;
        }
        if let Some(b) = nested_bool(&raw, "calculator", "thousandsSeparator") {
            s.calculator_grouping = b;
        }
        if let Some(b) = nested_bool(&raw, "windowsSettings", "enabled") {
            s.windows_settings_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "systemActions", "enabled") {
            s.system_actions_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "systemActions", "confirm") {
            s.system_actions_confirm = b;
        }
        if let Some(b) = nested_bool(&raw, "windowManagement", "enabled") {
            s.window_management_enabled = b;
        }
        if let Some(show) = nested_bool(&raw, "windowManagement", "showInLauncher") {
            s.window_management_show_in_launcher = show;
        }
        if let Some(hotkeys) = raw
            .get("windowManagement")
            .and_then(|wm| wm.get("hotkeys"))
            .and_then(Value::as_object)
        {
            s.window_management_hotkeys = hotkeys
                .iter()
                .filter_map(|(id, chord)| {
                    let id = id.strip_prefix("friday:window:").unwrap_or(id);
                    Some((id.to_owned(), chord.as_str()?.trim().to_owned()))
                })
                .collect();
        }
        if let Some(b) = nested_bool(&raw, "navigation", "enabled") {
            s.navigation_enabled = b;
        }
        s.switcher_app_hotkey =
            nested_str(&raw, "navigation", "switchAppWindowsHotkey").unwrap_or_default();
        if let Some(b) = nested_bool(&raw, "ai", "enabled") {
            s.ai_enabled = b;
        }
        s.ai_quick_ask_tab = nested_bool(&raw, "ai", "quickAskTab").unwrap_or(false);
        if let Some(b) = raw.get("loadSharedDefinitions").and_then(Value::as_bool) {
            s.shared_definitions_enabled = b;
        }
        s.shared_definition_files = raw
            .get("sharedDefinitionFiles")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|f| f.trim().to_owned())
                    .filter(|f| !f.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        if let Some(value) = nested_str(&raw, "notes", "tasksHotkey").or_else(|| {
            raw.get("tasksHotkey")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }) {
            s.tasks_hotkey = value;
        }
        if let Some(value) = nested_str(&raw, "ai", "actionsHotkey")
            .or_else(|| nested_str(&raw, "ai", "hotkey"))
            .or_else(|| {
                raw.get("aiHotkey")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
        {
            s.ai_hotkey = value;
        }
        s.snippets_global_expand = nested_bool(&raw, "snippets", "keywordExpansion")
            .or_else(|| nested_bool(&raw, "snippets", "globalExpand"))
            .unwrap_or(false);
        if let Some(cycle) = nested_str(&raw, "windowManagement", "cycle")
            .or_else(|| nested_str(&raw, "windowManagement", "cycleMode"))
        {
            s.window_cycle_mode = match cycle.to_ascii_lowercase().as_str() {
                "sizes" => WindowCycleMode::Sizes,
                "displays" => WindowCycleMode::Displays,
                _ => WindowCycleMode::Off,
            };
        }

        let registered_folders = raw
            .get("registeredFolders")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        let path = v.get("path")?.as_str()?.trim();
                        if path.is_empty() {
                            return None;
                        }
                        let max_depth = v
                            .get("maxDepth")
                            .and_then(Value::as_u64)
                            .unwrap_or(6)
                            .clamp(1, 20) as usize;
                        Some(RegisteredFolder {
                            path: path.to_owned(),
                            max_depth,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let quicklinks = raw
            .get("quicklinks")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .filter_map(|(index, v)| {
                        let name = v.get("name")?.as_str()?.trim();
                        let path = v.get("path").or_else(|| v.get("link"))?.as_str()?.trim();
                        if name.is_empty() || path.is_empty() {
                            return None;
                        }
                        let alias = v
                            .get("alias")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_owned();
                        Some(QuicklinkConfig {
                            id: definition_id("quicklinks", v, index),
                            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                            name: name.to_owned(),
                            path: path.to_owned(),
                            alias,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let commands = raw
            .get("commands")
            .and_then(Value::as_array)
            .map(|arr| {
                let mut names = HashSet::new();
                arr.iter()
                    .enumerate()
                    .filter_map(|(index, v)| {
                        let (source_name, command) = parse_personal_command(index, v)?;
                        // C# forms the registry ID from the original name using ordinal equality.
                        (!command.enabled || names.insert(source_name)).then_some(command)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let web_search_engine = raw
            .get("webSearch")
            .and_then(|v| v.get("engine"))
            .and_then(Value::as_str)
            .map(canonical_search_engine)
            .unwrap_or("Google")
            .to_owned();

        s.notes_folder = raw
            .get("notes")
            .and_then(|v| v.get("folder"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();

        let window_gap = raw
            .get("windowManagement")
            .and_then(|v| v.get("gap"))
            .and_then(Value::as_i64)
            .unwrap_or(i64::from(s.window_gap))
            .clamp(0, 32) as i32;
        s.window_gap = window_gap;
        s.web_search_engine = web_search_engine.clone();
        s.fallbacks_order = nested_str_list(&raw, "fallbacks", "order");
        s.fallbacks_disabled = nested_str_list(&raw, "fallbacks", "disabled");

        let ai = AiConfig::from_raw(&raw);
        s.ai_default_provider = ai.default_provider.clone();
        if let Some(action) = nested_str(&raw, "clipboard", "defaultAction") {
            s.clipboard_default_action = ClipboardAction::parse(&action);
        }
        if let Some(max) = raw
            .get("clipboard")
            .and_then(|c| c.get("maxItems"))
            .and_then(Value::as_i64)
        {
            s.clipboard_max_items = max.clamp(0, i64::from(u32::MAX)) as u32;
        }
        s.browser = raw
            .get("browser")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_owned);
        let mut hidden: Vec<String> = Vec::new();
        for id in nested_str_list(&raw, "applications", "hidden") {
            if !hidden.contains(&id) {
                hidden.push(id);
            }
        }
        s.applications_hidden = hidden;
        if let Some(aliases) = raw
            .get("applications")
            .and_then(|a| a.get("aliases"))
            .and_then(Value::as_object)
        {
            for (id, names) in aliases {
                let names: Vec<&str> = names
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                s.applications_aliases.insert(
                    id.clone(),
                    friday_core::settings::parse_app_aliases(&names.join(",")),
                );
            }
        }
        s.clipboard_excluded_apps = nested_str_list(&raw, "clipboard", "excludedApps");
        s.clipboard_excluded_titles = nested_str_list(&raw, "clipboard", "excludedWindowTitles");

        Self {
            settings: s,
            web_search_custom_url: nested_str(&raw, "webSearch", "customUrl"),
            raw,
            parse_failed,
            path: PathBuf::new(),
            created: false,
            warning: None,
            registered_folders,
            quicklinks,
            commands,
            web_search_engine,
            window_gap,
            ai,
        }
    }

    /// Merges `settings` back into `self.raw` (preserving unknown fields) and writes atomically.
    pub fn save(&mut self, paths: &FridayPaths, s: &FridaySettings) -> io::Result<()> {
        let mut next = self.clone();
        next.save_inner(paths, s)?;
        *self = next;
        Ok(())
    }

    fn save_inner(&mut self, paths: &FridayPaths, s: &FridaySettings) -> io::Result<()> {
        if self.parse_failed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "settings.json を読み取れなかったため、元のファイルを保持しました",
            ));
        }
        self.apply_to_raw(s);
        let json = serde_json::to_vec_pretty(&Value::Object(self.raw.clone()))
            .map_err(std::io::Error::other)?;
        write_atomic(&paths.settings_json(), &json)
    }

    /// `raw` as Friday would save it: every typed setting written back in its canonical form.
    /// Backup import compares settings after this so "Dark" vs a missing theme is no change.
    pub(crate) fn normalized_raw(raw: Map<String, Value>) -> Map<String, Value> {
        let mut loaded = Self::from_raw(raw, false);
        let settings = loaded.settings.clone();
        loaded.apply_to_raw(&settings);
        loaded.raw
    }

    /// Writes `s` into `self.raw`, keeping fields Friday does not model.
    fn apply_to_raw(&mut self, s: &FridaySettings) {
        self.settings = s.clone();
        self.raw.insert(
            "theme".to_owned(),
            Value::String(
                match s.theme {
                    ThemeMode::Dark => "Dark",
                    ThemeMode::Light => "Light",
                    ThemeMode::System => "System",
                }
                .to_owned(),
            ),
        );
        self.raw.insert(
            "darkPalette".to_owned(),
            Value::String(
                match s.dark_palette {
                    DarkPalette::Default => "standard",
                    DarkPalette::Midnight => "midnight",
                    DarkPalette::Forest => "forest",
                    DarkPalette::Plum => "plum",
                }
                .to_owned(),
            ),
        );
        self.raw.insert(
            "lightPalette".to_owned(),
            Value::String(
                match s.light_palette {
                    LightPalette::Default => "standard",
                    LightPalette::Mist => "mist",
                    LightPalette::Sage => "sage",
                    LightPalette::Lavender => "lavender",
                }
                .to_owned(),
            ),
        );
        self.raw.insert(
            "windowMode".to_owned(),
            Value::String(
                match s.window_mode {
                    WindowMode::Expanded => "Expanded",
                    WindowMode::Compact => "Compact",
                }
                .to_owned(),
            ),
        );
        self.raw.insert(
            "interfaceSize".to_owned(),
            Value::String(
                match s.interface_size {
                    InterfaceSize::Standard => "Standard",
                    InterfaceSize::Medium => "Large",
                    InterfaceSize::Large => "Larger",
                }
                .to_owned(),
            ),
        );
        self.raw.insert(
            "acrylicEnabled".to_owned(),
            Value::Bool(s.surface_material == SurfaceMaterial::Acrylic),
        );
        self.raw.insert(
            "acrylicDensity".to_owned(),
            Value::from(s.acrylic_opacity.round() as i64),
        );
        self.raw.insert(
            "acrylicLuminosity".to_owned(),
            Value::from(s.acrylic_luminosity.round() as i64),
        );
        self.raw
            .insert("hotkey".to_owned(), Value::String(s.palette_hotkey.clone()));
        self.raw.insert(
            "fileSearchHotkey".to_owned(),
            Value::String(s.file_search_hotkey.clone()),
        );
        self.raw.insert(
            "clipboardHotkey".to_owned(),
            Value::String(s.clipboard_hotkey.clone()),
        );
        self.raw.insert(
            "snippetHotkey".to_owned(),
            Value::String(s.snippet_hotkey.clone()),
        );
        self.raw.insert(
            "startWithWindows".to_owned(),
            Value::Bool(s.start_with_windows),
        );
        set_nested_bool(
            &mut self.raw,
            "update",
            "checkAutomatically",
            s.update_check_automatically,
        );
        self.raw.insert(
            "paletteDraggable".to_owned(),
            Value::Bool(s.palette_draggable),
        );
        self.raw.insert(
            "popToRootSeconds".to_owned(),
            Value::from(s.pop_to_root_seconds),
        );
        self.raw.insert(
            "escapeKeyBehavior".to_owned(),
            Value::String(
                match s.escape_key_behavior {
                    EscapeKeyBehavior::Ladder => "Ladder",
                    EscapeKeyBehavior::CloseAndPopToRoot => "CloseAndPopToRoot",
                }
                .to_owned(),
            ),
        );
        self.raw
            .insert("reducedMotion".to_owned(), Value::Bool(s.reduced_motion));
        set_nested_bool(&mut self.raw, "clipboard", "enabled", s.clipboard_enabled);
        // Rust-only key: written once it differs from the default, so C# files stay as they are.
        if !s.clipboard_exclude_passwords
            || nested_bool(&self.raw, "clipboard", "excludePasswords").is_some()
        {
            set_nested_bool(
                &mut self.raw,
                "clipboard",
                "excludePasswords",
                s.clipboard_exclude_passwords,
            );
        }
        set_nested_bool(&mut self.raw, "snippets", "enabled", s.snippets_enabled);
        set_nested_bool(
            &mut self.raw,
            "snippets",
            "showInLauncher",
            s.snippets_show_in_launcher,
        );
        set_nested_bool(
            &mut self.raw,
            "snippets",
            "keywordExpansion",
            s.snippets_global_expand,
        );
        set_nested_str(&mut self.raw, "notes", "tasksHotkey", &s.tasks_hotkey);
        set_nested_str(&mut self.raw, "ai", "actionsHotkey", &s.ai_hotkey);
        let mut disabled = s.fallbacks_disabled.clone();
        disabled.sort();
        disabled.dedup();
        for (section, key, list) in [
            ("clipboard", "excludedApps", &s.clipboard_excluded_apps),
            (
                "clipboard",
                "excludedWindowTitles",
                &s.clipboard_excluded_titles,
            ),
            ("fallbacks", "order", &s.fallbacks_order),
            ("fallbacks", "disabled", &disabled),
            ("applications", "hidden", &s.applications_hidden),
        ] {
            let present = self.raw.get(section).and_then(|c| c.get(key)).is_some();
            if present || !list.is_empty() {
                let entry = self
                    .raw
                    .entry(section.to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert(
                        key.to_owned(),
                        Value::Array(list.iter().cloned().map(Value::String).collect()),
                    );
                }
            }
        }
        // Written once set or changed from the default, so untouched C# files stay as they are.
        if s.clipboard_default_action != ClipboardAction::Paste
            || nested_str(&self.raw, "clipboard", "defaultAction").is_some()
        {
            set_nested_str(
                &mut self.raw,
                "clipboard",
                "defaultAction",
                s.clipboard_default_action.key(),
            );
        }
        if s.clipboard_max_items != friday_core::settings::DEFAULT_CLIPBOARD_MAX_ITEMS
            || self
                .raw
                .get("clipboard")
                .and_then(|c| c.get("maxItems"))
                .is_some()
        {
            set_nested_i64(
                &mut self.raw,
                "clipboard",
                "maxItems",
                i64::from(s.clipboard_max_items),
            );
        }
        let cycle = match s.window_cycle_mode {
            WindowCycleMode::Off => "off",
            WindowCycleMode::Sizes => "sizes",
            WindowCycleMode::Displays => "displays",
        };
        set_nested_str(&mut self.raw, "windowManagement", "cycleMode", cycle);
        set_nested_str(&mut self.raw, "windowManagement", "cycle", cycle);
        set_nested_bool(&mut self.raw, "notes", "enabled", s.notes_enabled);
        set_nested_bool(
            &mut self.raw,
            "tileLauncher",
            "enabled",
            s.tile_launcher_enabled,
        );
        set_nested_bool(
            &mut self.raw,
            "tileLauncher",
            "doubleControl",
            s.tile_double_ctrl,
        );
        set_nested_bool(
            &mut self.raw,
            "tileLauncher",
            "desktopDoubleClick",
            s.tile_desktop_double_click,
        );
        set_nested_bool(
            &mut self.raw,
            "tileLauncher",
            "openAtCursor",
            s.tile_open_at_cursor,
        );
        set_nested_bool(
            &mut self.raw,
            "tileLauncher",
            "hideOnMouseLeave",
            s.tile_auto_hide,
        );
        set_nested_bool(
            &mut self.raw,
            "calculator",
            "unitConversion",
            s.calculator_units,
        );
        set_nested_bool(
            &mut self.raw,
            "calculator",
            "thousandsSeparator",
            s.calculator_grouping,
        );
        set_nested_bool(
            &mut self.raw,
            "windowsSettings",
            "enabled",
            s.windows_settings_enabled,
        );
        set_nested_bool(
            &mut self.raw,
            "systemActions",
            "enabled",
            s.system_actions_enabled,
        );
        set_nested_bool(
            &mut self.raw,
            "systemActions",
            "confirm",
            s.system_actions_confirm,
        );
        set_nested_bool(
            &mut self.raw,
            "windowManagement",
            "enabled",
            s.window_management_enabled,
        );
        set_nested_bool(
            &mut self.raw,
            "windowManagement",
            "showInLauncher",
            s.window_management_show_in_launcher,
        );
        if let Some(wm) = self
            .raw
            .get_mut("windowManagement")
            .and_then(Value::as_object_mut)
        {
            wm.insert(
                "hotkeys".into(),
                Value::Object(
                    s.window_management_hotkeys
                        .iter()
                        .filter(|(_, chord)| !chord.trim().is_empty())
                        .map(|(id, chord)| (id.clone(), Value::String(chord.clone())))
                        .collect(),
                ),
            );
        }
        set_nested_bool(&mut self.raw, "navigation", "enabled", s.navigation_enabled);
        set_nested_bool(&mut self.raw, "ai", "enabled", s.ai_enabled);
        set_nested_bool(&mut self.raw, "ai", "quickAskTab", s.ai_quick_ask_tab);
        set_nested_str(&mut self.raw, "notes", "hotkey", &s.notes_hotkey);
        set_nested_str(
            &mut self.raw,
            "notes",
            "createHotkey",
            &s.notes_create_hotkey,
        );
        set_nested_str(
            &mut self.raw,
            "notes",
            "searchHotkey",
            &s.notes_search_hotkey,
        );
        set_nested_str(&mut self.raw, "notes", "folder", s.notes_folder.trim());
        set_nested_str(
            &mut self.raw,
            "notes",
            "taskInbox",
            s.notes_task_inbox.trim(),
        );
        set_nested_bool(
            &mut self.raw,
            "notes",
            "renderMarkdown",
            s.notes_render_markdown,
        );
        set_nested_bool(
            &mut self.raw,
            "notes",
            "showFormattingBar",
            s.notes_show_formatting_bar,
        );
        set_nested_str(
            &mut self.raw,
            "navigation",
            "switchWindowsHotkey",
            &s.switcher_hotkey,
        );
        set_nested_str(
            &mut self.raw,
            "navigation",
            "switchAppWindowsHotkey",
            &s.switcher_app_hotkey,
        );
        set_nested_str(&mut self.raw, "tileLauncher", "hotkey", &s.tile_hotkey);
        set_nested_i64(
            &mut self.raw,
            "clipboard",
            "retentionDays",
            i64::from(s.clipboard_retention_days),
        );
        set_nested_i64(
            &mut self.raw,
            "windowManagement",
            "gap",
            i64::from(s.window_gap.clamp(0, 32)),
        );
        set_nested_str(&mut self.raw, "webSearch", "engine", &s.web_search_engine);
        let aliases_present = self
            .raw
            .get("applications")
            .and_then(|a| a.get("aliases"))
            .is_some();
        if aliases_present || !s.applications_aliases.is_empty() {
            let aliases: Map<String, Value> = s
                .applications_aliases
                .iter()
                .filter(|(_, names)| !names.is_empty())
                .map(|(id, names)| {
                    (
                        id.clone(),
                        Value::Array(names.iter().cloned().map(Value::String).collect()),
                    )
                })
                .collect();
            let entry = self
                .raw
                .entry("applications".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("aliases".to_owned(), Value::Object(aliases));
            }
        }
        // C# serializes with `WhenWritingNull`: Windows' default browser leaves no key.
        match &s.browser {
            Some(key) => {
                self.raw
                    .insert("browser".to_owned(), Value::String(key.clone()));
            }
            None => {
                self.raw.remove("browser");
            }
        }
        self.window_gap = s.window_gap.clamp(0, 32);
        self.web_search_engine = s.web_search_engine.clone();
        self.ai.default_provider = s.ai_default_provider.clone();
        self.ai.write_to_raw(&mut self.raw);

        let old_folders = self.raw.get("registeredFolders").and_then(Value::as_array);
        let folders_json: Vec<Value> = self
            .registered_folders
            .iter()
            .map(|folder| {
                let mut row = old_folders
                    .and_then(|rows| {
                        rows.iter().find(|row| {
                            row.get("path").and_then(Value::as_str).is_some_and(|path| {
                                crate::win32::eq_ordinal_ignore_case(path.trim(), &folder.path)
                            })
                        })
                    })
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new()));
                row["path"] = Value::String(folder.path.clone());
                row["maxDepth"] = Value::from(folder.max_depth);
                row
            })
            .collect();
        self.raw
            .insert("registeredFolders".to_owned(), Value::Array(folders_json));

        self.raw.insert(
            "loadSharedDefinitions".to_owned(),
            Value::Bool(s.shared_definitions_enabled),
        );
        if self.raw.contains_key("sharedDefinitionFiles") || !s.shared_definition_files.is_empty() {
            self.raw.insert(
                "sharedDefinitionFiles".to_owned(),
                Value::Array(
                    s.shared_definition_files
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
        }
    }
}

fn create_settings(path: &Path, raw: &Map<String, Value>) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let json = serde_json::to_string_pretty(raw)?;
    fs::create_dir_all(path.parent().expect("settings path has a parent"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let staged = path.with_file_name(format!(
        ".settings.json.new.{}.{stamp}.{sequence}",
        std::process::id()
    ));
    write_new_note(&staged, &json)?;
    // Publish the complete file without overwriting a profile created by another process.
    let result = fs::hard_link(&staged, path);
    let _ = fs::remove_file(&staged);
    result
}

#[derive(Clone, Copy)]
enum SettingsType {
    String,
    Bool,
    Integer,
    Number,
    Enum,
    Array(&'static SettingsType),
    Object(&'static [(&'static str, SettingsType)]),
    Dictionary(&'static SettingsType),
}

impl SettingsType {
    fn mismatch(self, value: &Value) -> Option<String> {
        use SettingsType::*;
        match self {
            String if value.is_string() || value.is_null() => None,
            Bool if value.is_boolean() => None,
            Integer if value.is_i64() || value.is_u64() => None,
            Number if value.is_number() => None,
            Enum if value.is_string() || value.is_i64() || value.is_u64() => None,
            Array(_) | Object(_) | Dictionary(_) if value.is_null() => None,
            Array(item) if let Some(values) = value.as_array() => {
                values.iter().enumerate().find_map(|(index, value)| {
                    item.mismatch(value)
                        .map(|error| format!("[{index}]{error}"))
                })
            }
            Object(fields) if let Some(values) = value.as_object() => {
                field_type_error(values, fields)
            }
            Dictionary(item) if let Some(values) = value.as_object() => {
                values.iter().find_map(|(key, value)| {
                    item.mismatch(value).map(|error| format!(".{key}{error}"))
                })
            }
            _ => Some(" の JSON 型が不正です".to_owned()),
        }
    }
}

fn field_type_error(raw: &Map<String, Value>, fields: &[(&str, SettingsType)]) -> Option<String> {
    fields.iter().find_map(|(key, expected)| {
        expected
            .mismatch(raw.get(*key)?)
            .map(|error| format!(".{key}{error}"))
    })
}

fn settings_type_error(raw: &Map<String, Value>) -> Option<String> {
    use SettingsType::*;
    const STRINGS: SettingsType = Array(&String);
    const CLI: SettingsType = Object(&[
        ("enabled", Bool),
        ("executable", String),
        ("model", String),
        ("hiddenModels", STRINGS),
    ]);
    const FIELDS: &[(&str, SettingsType)] = &[
        ("theme", Enum),
        ("darkPalette", String),
        ("lightPalette", String),
        ("windowMode", Enum),
        ("interfaceSize", Enum),
        ("acrylicEnabled", Bool),
        ("acrylicDensity", Number),
        ("acrylicLuminosity", Number),
        ("hotkey", String),
        ("PaletteHotkey", String),
        ("paletteHotkey", String),
        ("palette_hotkey", String),
        ("fileSearchHotkey", String),
        ("clipboardHotkey", String),
        ("snippetHotkey", String),
        ("tasksHotkey", String),
        ("aiHotkey", String),
        ("startWithWindows", Bool),
        ("paletteDraggable", Bool),
        ("popToRootSeconds", Integer),
        ("escapeKeyBehavior", Enum),
        ("reducedMotion", Bool),
        ("loadSharedDefinitions", Bool),
        ("sharedDefinitionFiles", STRINGS),
        ("browser", String),
        (
            "registeredFolders",
            Array(&Object(&[("path", String), ("maxDepth", Integer)])),
        ),
        (
            "quicklinks",
            Array(&Object(&[
                ("id", String),
                ("enabled", Bool),
                ("name", String),
                ("path", String),
                ("link", String),
                ("alias", String),
            ])),
        ),
        (
            "commands",
            Array(&Object(&[
                ("id", String),
                ("enabled", Bool),
                ("name", String),
                ("file", String),
                ("command", String),
                ("path", String),
                ("alias", String),
                ("args", String),
                ("workingDirectory", String),
            ])),
        ),
        (
            "notes",
            Object(&[
                ("enabled", Bool),
                ("folder", String),
                ("hotkey", String),
                ("createHotkey", String),
                ("searchHotkey", String),
                ("tasksHotkey", String),
                ("taskInbox", String),
                ("renderMarkdown", Bool),
                ("showFormattingBar", Bool),
            ]),
        ),
        (
            "clipboard",
            Object(&[
                ("enabled", Bool),
                ("retentionDays", Integer),
                ("maxItems", Integer),
                ("defaultAction", Enum),
                ("searchTextInImages", Bool),
                ("excludePasswords", Bool),
                ("excludedApps", STRINGS),
                ("excludedWindowTitles", STRINGS),
            ]),
        ),
        (
            "snippets",
            Object(&[
                ("enabled", Bool),
                ("showInLauncher", Bool),
                ("keywordExpansion", Bool),
                ("globalExpand", Bool),
            ]),
        ),
        (
            "tileLauncher",
            Object(&[
                ("enabled", Bool),
                ("hotkey", String),
                ("doubleControl", Bool),
                ("desktopDoubleClick", Bool),
                ("openAtCursor", Bool),
                ("hideOnMouseLeave", Bool),
            ]),
        ),
        (
            "navigation",
            Object(&[
                ("enabled", Bool),
                ("switchWindowsHotkey", String),
                ("switchAppWindowsHotkey", String),
            ]),
        ),
        (
            "windowManagement",
            Object(&[
                ("enabled", Bool),
                ("showInLauncher", Bool),
                ("gap", Integer),
                ("cycle", String),
                ("cycleMode", String),
                ("hotkeys", Dictionary(&String)),
            ]),
        ),
        ("windowsSettings", Object(&[("enabled", Bool)])),
        (
            "systemActions",
            Object(&[("enabled", Bool), ("confirm", Bool)]),
        ),
        (
            "calculator",
            Object(&[("unitConversion", Bool), ("thousandsSeparator", Bool)]),
        ),
        (
            "applications",
            Object(&[("hidden", STRINGS), ("aliases", Dictionary(&STRINGS))]),
        ),
        (
            "webSearch",
            Object(&[("engine", Enum), ("customUrl", String)]),
        ),
        (
            "fallbacks",
            Object(&[("order", STRINGS), ("disabled", STRINGS)]),
        ),
        (
            "update",
            Object(&[("checkAutomatically", Bool), ("feed", String)]),
        ),
        (
            "ai",
            Object(&[
                ("enabled", Bool),
                ("quickAskTab", Bool),
                ("defaultProvider", String),
                ("actionsHotkey", String),
                ("hotkey", String),
                ("keepWarmMinutes", Integer),
                (
                    "providers",
                    Object(&[
                        ("claude", CLI),
                        ("codex", CLI),
                        (
                            "gemini",
                            Object(&[("enabled", Bool), ("executable", String)]),
                        ),
                        (
                            "chatgpt",
                            Object(&[
                                ("enabled", Bool),
                                ("model", String),
                                ("hiddenModels", STRINGS),
                            ]),
                        ),
                        (
                            "copilot",
                            Object(&[
                                ("enabled", Bool),
                                ("model", String),
                                ("hiddenModels", STRINGS),
                                ("tenantId", String),
                                ("clientId", String),
                            ]),
                        ),
                        (
                            "ollama",
                            Object(&[
                                ("enabled", Bool),
                                ("model", String),
                                ("hiddenModels", STRINGS),
                                ("endpoint", String),
                            ]),
                        ),
                    ]),
                ),
            ]),
        ),
    ];
    field_type_error(raw, FIELDS).map(|error| format!("settings{error}"))
}

fn definition_id(section: &str, item: &Value, index: usize) -> String {
    item.get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map_or_else(|| format!("{section}-legacy-{index}"), str::to_owned)
}

fn parse_personal_command(index: usize, value: &Value) -> Option<(&str, CommandConfig)> {
    let source_name = value.get("name")?.as_str()?;
    let name = source_name.trim();
    if name.is_empty() {
        return None;
    }
    let command = ["file", "command", "path"].into_iter().find_map(|key| {
        value
            .get(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })?;
    let alias = value
        .get("alias")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    Some((
        source_name,
        CommandConfig {
            id: definition_id("commands", value, index),
            enabled: value
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            name: name.to_owned(),
            command: command.to_owned(),
            args: value.get("args").and_then(Value::as_str).map(str::to_owned),
            working_directory: value
                .get("workingDirectory")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            alias: alias.to_owned(),
        },
    ))
}

impl LoadedSettings {
    pub(crate) fn change_definition(
        &mut self,
        paths: &FridayPaths,
        section: &str,
        id: &str,
        replacement: Option<Value>,
    ) -> Result<(), String> {
        let mut raw = self.raw.clone();
        let value = raw
            .entry(section)
            .or_insert_with(|| Value::Array(Vec::new()));
        let items = value
            .as_array_mut()
            .ok_or_else(|| format!("{section} は配列ではありません"))?;
        // Persist generated IDs before changing positions so other legacy rows keep their IDs.
        for (index, item) in items.iter_mut().enumerate() {
            let id = definition_id(section, item, index);
            if let Some(object) = item.as_object_mut() {
                object.insert("id".to_owned(), Value::String(id));
            }
        }
        match (
            items
                .iter()
                .position(|item| item.get("id").and_then(Value::as_str) == Some(id)),
            replacement,
        ) {
            (Some(index), Some(Value::Object(update))) => {
                items[index]
                    .as_object_mut()
                    .expect("identified definition is an object")
                    .extend(update);
            }
            (None, Some(item)) => items.push(item),
            (Some(index), None) => {
                items.remove(index);
            }
            (None, None) => return Err("設定項目が見つかりません".to_owned()),
            (Some(_), Some(_)) => unreachable!("definition update must be an object"),
        }
        let mut next = Self::from_raw(raw, self.parse_failed);
        next.path = self.path.clone();
        next.created = self.created;
        next.warning = self.warning.clone();
        next.save_inner(paths, &self.settings)
            .map_err(|error| error.to_string())?;
        *self = next;
        Ok(())
    }
}

fn nested_bool(map: &Map<String, Value>, section: &str, key: &str) -> Option<bool> {
    map.get(section)?.as_object()?.get(key)?.as_bool()
}

fn nested_str(map: &Map<String, Value>, section: &str, key: &str) -> Option<String> {
    map.get(section)?
        .as_object()?
        .get(key)?
        .as_str()
        .map(|s| s.trim().to_owned())
}

fn nested_str_list(map: &Map<String, Value>, section: &str, key: &str) -> Vec<String> {
    map.get(section)
        .and_then(Value::as_object)
        .and_then(|obj| obj.get(key))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn set_nested_bool(map: &mut Map<String, Value>, section: &str, key: &str, val: bool) {
    let entry = map
        .entry(section.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = entry.as_object_mut() {
        obj.insert(key.to_owned(), Value::Bool(val));
    }
}

fn set_nested_str(map: &mut Map<String, Value>, section: &str, key: &str, val: &str) {
    let entry = map
        .entry(section.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = entry.as_object_mut() {
        obj.insert(key.to_owned(), Value::String(val.to_owned()));
    }
}

fn set_nested_i64(map: &mut Map<String, Value>, section: &str, key: &str, val: i64) {
    let entry = map
        .entry(section.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(obj) = entry.as_object_mut() {
        obj.insert(key.to_owned(), Value::from(val));
    }
}

pub(crate) fn validate_backup_settings(settings: &Map<String, Value>) -> Result<(), String> {
    for section in [
        "clipboard",
        "snippets",
        "notes",
        "tileLauncher",
        "calculator",
        "windowsSettings",
        "systemActions",
        "windowManagement",
        "navigation",
        "ai",
        "webSearch",
    ] {
        if settings
            .get(section)
            .is_some_and(|value| !value.is_null() && !value.is_object())
        {
            return Err(format!("バックアップの settings.{section} が不正です"));
        }
    }
    let parsed = LoadedSettings::from_raw(settings.clone(), false);
    if let Some(value) = settings.get("quicklinks").filter(|value| !value.is_null())
        && value
            .as_array()
            .is_none_or(|entries| entries.len() != parsed.quicklinks.len())
    {
        return Err("バックアップの quicklinks が不正です".to_owned());
    }
    if let Some(value) = settings.get("commands").filter(|value| !value.is_null())
        && value.as_array().is_none_or(|entries| {
            entries
                .iter()
                .enumerate()
                .any(|(index, value)| parse_personal_command(index, value).is_none())
        })
    {
        return Err("バックアップの commands が不正です".to_owned());
    }
    Ok(())
}

static IMPORT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const IMPORT_JOURNAL: &str = ".friday-backup-import";
const JOURNAL_MAGIC: &[u8] = b"friday-backup-rollback-v1\0";
const BACKUP_FILES: [&str; 3] = ["settings.json", "tiles.json", "snippets.json"];

/// Old v0.2.2 import journal; kept for tests of the start-up rollback.
#[cfg(test)]
fn backup_snapshot(paths: &FridayPaths, updates: &[(PathBuf, Value)]) -> io::Result<Vec<u8>> {
    let mut journal = JOURNAL_MAGIC.to_vec();
    for (index, file) in BACKUP_FILES.iter().enumerate() {
        let path = paths.roaming.join(file);
        if !updates.iter().any(|(target, _)| target == &path) {
            continue;
        }
        journal.push(index as u8);
        match fs::read(path) {
            Ok(original) => {
                journal.extend_from_slice(&(original.len() as u64).to_le_bytes());
                journal.extend_from_slice(&original);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                journal.extend_from_slice(&u64::MAX.to_le_bytes());
            }
            Err(error) => return Err(error),
        }
    }
    Ok(journal)
}

pub(crate) fn recover_backup_import(paths: &FridayPaths) -> io::Result<()> {
    let _import = IMPORT_LOCK.lock().unwrap();
    rollback_pending_backup(paths)
}

fn rollback_pending_backup(paths: &FridayPaths) -> io::Result<()> {
    let journal_path = paths.roaming.join(IMPORT_JOURNAL);
    let journal = match fs::read(&journal_path) {
        Ok(journal) => journal,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "バックアップの復元記録が不正です",
        )
    };
    let mut data = journal.strip_prefix(JOURNAL_MAGIC).ok_or_else(invalid)?;
    let mut original = Vec::new();
    while !data.is_empty() {
        let Some((meta, rest)) = data.split_first_chunk::<9>() else {
            return Err(invalid());
        };
        let Some(filename) = BACKUP_FILES.get(usize::from(meta[0])) else {
            return Err(invalid());
        };
        let len = u64::from_le_bytes(meta[1..].try_into().unwrap());
        if len == u64::MAX {
            original.push((filename, None));
            data = rest;
        } else {
            let len = usize::try_from(len).map_err(|_| invalid())?;
            let (bytes, tail) = rest.split_at_checked(len).ok_or_else(invalid)?;
            original.push((filename, Some(bytes)));
            data = tail;
        }
    }
    let mut first_error = None;
    for (filename, bytes) in original.into_iter().rev() {
        let path = paths.roaming.join(filename);
        let result = match bytes {
            Some(bytes) if fs::read(&path).ok().as_deref() == Some(bytes) => Ok(()),
            Some(bytes) => write_atomic(&path, bytes),
            None => match fs::remove_file(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            },
        };
        if let Err(error) = result {
            first_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    fs::remove_file(journal_path)
}

#[cfg(test)]
fn write_backup_updates(paths: &FridayPaths, updates: Vec<(PathBuf, Value)>) -> Result<(), String> {
    let journal = backup_snapshot(paths, &updates)
        .map_err(|error| format!("読み込み前のファイルを保存できません: {error}"))?;
    let staged = updates
        .into_iter()
        .map(|(path, value)| serde_json::to_vec_pretty(&value).map(|bytes| (path, bytes)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let journal_path = paths.roaming.join(IMPORT_JOURNAL);
    write_atomic(&journal_path, &journal)
        .map_err(|error| format!("復元記録を作成できません: {error}"))?;
    drop(journal);

    let apply = || -> io::Result<()> {
        for (path, bytes) in &staged {
            write_atomic(path, bytes)?;
        }
        fs::remove_file(&journal_path)
    };
    if let Err(error) = apply() {
        let mut message = format!("バックアップを読み込めません: {error}");
        if let Err(rollback) = rollback_pending_backup(paths) {
            message.push_str(&format!(
                "\n読み込み前のファイルを復元できません: {rollback}"
            ));
        }
        return Err(message);
    }
    Ok(())
}

// ---------- Tiles (`tiles.json`, Old Friday PascalCase schema compatible) ----------

#[derive(Debug, Serialize, Deserialize)]
struct TilesFile {
    #[serde(rename = "Pages", default)]
    pages: Vec<TilePageFile>,
}

#[derive(Debug, Serialize, Deserialize)]
struct TilePageFile {
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Slots", default)]
    slots: Vec<Option<TileSlotFile>>,
    #[serde(rename = "Columns", default = "default_cols")]
    columns: usize,
    #[serde(rename = "Rows", default = "default_rows")]
    rows: usize,
    #[serde(rename = "Size", default = "default_size")]
    size: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct TileSlotFile {
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Path", default)]
    path: String,
    #[serde(rename = "Folder", default)]
    folder: Option<bool>,
}

fn default_cols() -> usize {
    6
}
fn default_rows() -> usize {
    4
}

fn default_size() -> String {
    "Compact".to_owned()
}

pub fn load_tiles(paths: &FridayPaths) -> Vec<TileTab> {
    let Ok(file) = read_tiles_file(paths) else {
        return default_tile_tabs();
    };
    if file.pages.is_empty() {
        return default_tile_tabs();
    }
    file.pages
        .into_iter()
        .enumerate()
        .map(|(idx, page)| {
            let columns = page.columns.clamp(1, 20);
            let rows = page.rows.clamp(1, 20);
            let size = match page.size.to_ascii_lowercase().as_str() {
                "compact" | "small" => TileSize::Small,
                "large" => TileSize::Large,
                _ => TileSize::Standard,
            };
            let mut slots: Vec<Option<TileSlot>> = page
                .slots
                .into_iter()
                .map(|slot_opt| {
                    slot_opt.map(|sl| {
                        let is_dir = sl.folder.unwrap_or_else(|| {
                            if friday_core::tile_sizing::is_unc_target(&sl.path) {
                                Path::new(sl.path.trim_end_matches(['\\', '/']))
                                    .extension()
                                    .is_none()
                            } else {
                                Path::new(&sl.path).is_dir()
                            }
                        });
                        TileSlot {
                            name: sl.name,
                            icon: icon_for_path(&sl.path, is_dir),
                            path: sl.path,
                            folder: sl.folder,
                        }
                    })
                })
                .collect();
            slots.resize(columns * rows, None);
            TileTab {
                id: format!("tab-{idx}"),
                name: if page.name.is_empty() {
                    format!("タブ {}", idx + 1)
                } else {
                    page.name
                },
                columns,
                rows,
                size,
                slots,
            }
        })
        .collect()
}

/// `tiles.json` exists but cannot be read or parsed (C# `TileWindow._readOnly`): the launcher
/// then shows the defaults read-only and never overwrites the file.
#[must_use]
pub fn tiles_file_unreadable(paths: &FridayPaths) -> bool {
    read_tiles_file(paths).is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound)
}

fn read_tiles_file(paths: &FridayPaths) -> std::io::Result<TilesFile> {
    let text = fs::read_to_string(paths.tiles_json())?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

pub fn save_tiles(paths: &FridayPaths, tabs: &[TileTab]) -> std::io::Result<()> {
    if let Err(error) = read_tiles_file(paths)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error);
    }
    let file = TilesFile {
        pages: tabs
            .iter()
            .map(|t| TilePageFile {
                name: t.name.clone(),
                slots: t
                    .slots
                    .iter()
                    .map(|opt| {
                        opt.as_ref().map(|sl| TileSlotFile {
                            name: sl.name.clone(),
                            path: sl.path.clone(),
                            folder: sl.folder,
                        })
                    })
                    .collect(),
                columns: t.columns,
                rows: t.rows,
                size: match t.size {
                    TileSize::Small => "Compact".to_owned(),
                    TileSize::Standard => "Standard".to_owned(),
                    TileSize::Large => "Large".to_owned(),
                },
            })
            .collect(),
    };
    let json = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    write_atomic(&paths.tiles_json(), &json)
}

fn default_tile_tabs() -> Vec<TileTab> {
    vec![TileTab {
        id: "tab-0".to_owned(),
        name: "よく使う".to_owned(),
        columns: 5,
        rows: 3,
        size: TileSize::Standard,
        slots: vec![None; 15],
    }]
}

// ---------- Notes (`notes/*.md`) & Live Markdown Tasks ----------

pub fn notes_dir(paths: &FridayPaths, configured: &str) -> PathBuf {
    let folder = if configured.trim().is_empty() {
        paths.default_notes_dir()
    } else {
        paths.roaming.join(expand_windows_vars(configured.trim()))
    };
    std::path::absolute(&folder).unwrap_or(folder)
}

fn expand_windows_vars(raw: &str) -> String {
    let mut expanded = String::new();
    let mut rest = raw;
    while let Some((before, after)) = rest.split_once('%') {
        expanded.push_str(before);
        let Some((name, tail)) = after.split_once('%') else {
            expanded.push('%');
            expanded.push_str(after);
            return expanded;
        };
        if let Ok(value) = std::env::var(name) {
            expanded.push_str(&value);
        } else {
            expanded.push('%');
            expanded.push_str(name);
            expanded.push('%');
        }
        rest = tail;
    }
    expanded.push_str(rest);
    expanded
}

pub fn read_note(path: &Path) -> io::Result<String> {
    let source = fs::read_to_string(path)?;
    let source = source.strip_prefix('\u{feff}').unwrap_or(&source);
    Ok(source.replace("\r\n", "\n").replace('\r', "\n"))
}

pub fn note_read_error(title: &str, error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::InvalidData {
        format!("「{title}」は UTF-8 ではないため開けません。")
    } else {
        format!("ノートを読めません: {error}")
    }
}

pub fn load_notes(dir: &Path) -> Vec<NoteDocument> {
    read_notes(dir).unwrap_or_default()
}

pub fn read_notes(dir: &Path) -> io::Result<Vec<NoteDocument>> {
    let now = now_unix();
    let mut entries = Vec::new();
    match fs::read_dir(dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                let path = entry.path();
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                if !metadata.is_file() || entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    // Hide hidden, system and reparse-point files, as the WinUI repository does.
                    if metadata.file_attributes() & 0x406 != 0 {
                        continue;
                    }
                }
                if !path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
                {
                    continue;
                }
                let title = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("無題")
                    .to_owned();
                let (body, read_error) = match read_note(&path) {
                    Ok(body) => (body, None),
                    Err(error) => (String::new(), Some(note_read_error(&title, &error))),
                };
                let stamp = friday_core::notes::NoteStamp::from_metadata(&metadata);
                let modified = stamp.map(|stamp| stamp.modified);
                let modified_unix = modified
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(now);
                let (updated_label, _) = format_relative_time(modified_unix, now);
                entries.push((
                    modified,
                    friday_core::note_title::note_display_title(&title, &body),
                    NoteDocument {
                        id: path.to_string_lossy().into_owned(),
                        title,
                        body,
                        updated_label,
                        read_error,
                        stamp,
                    },
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| crate::win32::compare_japanese(&a.1, &b.1))
    });
    Ok(entries.into_iter().map(|(_, _, doc)| doc).collect())
}

// Resolve only immediate Markdown children of the configured folder.
pub fn note_path<'a>(dir: &Path, id: &'a str) -> Result<&'a Path, String> {
    let path = Path::new(id);
    if path.parent() == Some(dir)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        Ok(path)
    } else {
        Err("ノートの保存先が変わりました。".into())
    }
}

pub fn claim_note(
    dir: &Path,
    title: &str,
    except: Option<&Path>,
    mut write: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let occupied = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    for number in 1..10_000 {
        let name = if number == 1 {
            format!("{title}.md")
        } else {
            format!("{title} {number}.md")
        };
        let path = dir.join(&name);
        if except == Some(path.as_path()) && path.is_file() {
            return Ok(path);
        }
        let is_source = except.is_some_and(|old| {
            crate::win32::eq_ordinal_ignore_case(&old.to_string_lossy(), &path.to_string_lossy())
        });
        if !is_source
            && occupied
                .iter()
                .any(|other| crate::win32::eq_ordinal_ignore_case(&other.to_string_lossy(), &name))
        {
            continue;
        }
        match write(&path) {
            Ok(()) => return Ok(path),
            Err(error)
                if !is_source
                    && (error.kind() == io::ErrorKind::AlreadyExists || path.is_dir()) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("空いている名前が見つかりません。"))
}

pub fn write_new_note(path: &Path, body: &str) -> io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    if let Err(error) = file.write_all(body.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

pub fn save_note(dir: &Path, note: &mut NoteDocument) -> io::Result<()> {
    if Path::new(&note.id)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return write_atomic(Path::new(&note.id), note.body.as_bytes());
    }
    let safe_title: String = note
        .title
        .chars()
        .map(|ch| {
            if ch.is_control() || r#"\/:*?"<>|"#.contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let mut stem = safe_title.trim_matches(['.', ' ']).to_owned();
    if stem.is_empty() {
        stem = friday_core::note_title::UNTITLED.to_owned();
    }
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        stem.insert(0, '_');
    }
    fs::create_dir_all(dir)?;
    let occupied = fs::read_dir(dir)?
        .map(|result| result.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    for number in 1.. {
        let suffix = if number == 1 {
            ".md".to_owned()
        } else {
            format!(" {number}.md")
        };
        // Leave room for the sibling temporary filename used on later saves.
        let limit = 200 - suffix.len();
        let mut end = 0;
        let mut units = 0;
        for ch in stem.chars() {
            units += ch.len_utf16();
            if units > limit || end + ch.len_utf8() > limit {
                break;
            }
            end += ch.len_utf8();
        }
        let name = format!("{}{suffix}", stem[..end].trim_end_matches(['.', ' ']));
        if occupied
            .iter()
            .any(|other| crate::win32::eq_ordinal_ignore_case(&other.to_string_lossy(), &name))
        {
            continue;
        }
        let path = dir.join(name);
        let mut file = match fs::File::create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists || path.is_dir() => continue,
            Err(error) => return Err(error),
        };
        if let Err(error) = file.write_all(note.body.as_bytes()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        note.id = path.to_string_lossy().into_owned();
        return Ok(());
    }
    unreachable!()
}

struct Checkbox<'a> {
    line: usize,
    state_at: usize,
    end: usize,
    checked: bool,
    text: &'a str,
}

fn task_checkboxes(body: &str) -> impl Iterator<Item = Checkbox<'_>> {
    let mut offset = 0;
    let mut fence = None;
    body.split_inclusive('\n')
        .enumerate()
        .filter_map(move |(index, raw)| {
            let start = offset;
            offset += raw.len();
            let line = raw
                .strip_suffix('\n')
                .map_or(raw, |line| line.strip_suffix('\r').unwrap_or(line));
            let fence_line = line.trim_start_matches(' ');
            if line.len() - fence_line.len() <= 3
                && let Some(&marker @ (b'`' | b'~')) = fence_line.as_bytes().first()
            {
                let count = fence_line
                    .bytes()
                    .take_while(|&byte| byte == marker)
                    .count();
                let rest = &fence_line[count..];
                if let Some((open_marker, width)) = fence {
                    if marker == open_marker
                        && count >= width
                        && rest.trim_matches([' ', '\t']).is_empty()
                    {
                        fence = None;
                    }
                } else if count >= 3 && (marker != b'`' || !rest.contains('`')) {
                    fence = Some((marker, count));
                }
                return None;
            }
            if fence.is_some() {
                return None;
            }
            let item = line.trim_start_matches([' ', '\t']);
            if !matches!(item.as_bytes(), [b'-' | b'*' | b'+', b' ' | b'\t', ..]) {
                return None;
            }
            let checkbox = item[1..].trim_start_matches([' ', '\t']);
            let [b'[', state @ (b' ' | b'x' | b'X'), b']', rest @ ..] = checkbox.as_bytes() else {
                return None;
            };
            if !rest.is_empty() && !matches!(rest[0], b' ' | b'\t') {
                return None;
            }
            Some(Checkbox {
                line: index,
                state_at: start + line.len() - checkbox.len() + 1,
                end: start + line.len(),
                checked: *state != b' ',
                text: &checkbox[3..],
            })
        })
}

fn completion_stamp_start(line: &str) -> Option<usize> {
    let (prefix, date) = line.trim_end_matches([' ', '\t']).rsplit_once(" ✅ ")?;
    let [y1, y2, y3, y4, b'-', m1, m2, b'-', d1, d2] = date.as_bytes() else {
        return None;
    };
    [y1, y2, y3, y4, m1, m2, d1, d2]
        .into_iter()
        .all(u8::is_ascii_digit)
        .then_some(prefix.len())
}

/// Extracts Markdown checkbox tasks across all notes.
pub fn extract_tasks(notes: &[NoteDocument]) -> Vec<TaskEntry> {
    let mut tasks = Vec::new();
    for note in notes {
        let mut checkboxes = task_checkboxes(&note.body).peekable();
        if checkboxes.peek().is_none() {
            continue;
        }
        let note_title = note.display_title();
        for checkbox in checkboxes {
            let text = checkbox.text;
            let text = if checkbox.checked {
                completion_stamp_start(text).map_or(text, |at| &text[..at])
            } else {
                text
            };
            tasks.push(TaskEntry {
                id: ItemId(format!("task:{}#{}", note.id, checkbox.line)),
                text: text.trim().to_owned(),
                completed: checkbox.checked,
                due_label: None,
                note_id: note.id.clone(),
                note_title: note_title.clone(),
            });
        }
    }
    tasks
}

/// Toggles a checkbox task inside its owning note's Markdown body and returns the new completion state.
pub fn toggle_task_in_notes(notes: &mut [NoteDocument], task_id: &ItemId) -> Option<(usize, bool)> {
    let rest = task_id.0.strip_prefix("task:")?;
    let (note_id, line_str) = rest.rsplit_once('#')?;
    let line_idx: usize = line_str.parse().ok()?;
    let note_pos = notes.iter().position(|n| n.id == note_id)?;
    let body = &mut notes[note_pos].body;
    let Checkbox {
        state_at,
        end,
        checked,
        ..
    } = task_checkboxes(body).find(|task| task.line == line_idx)?;
    let content_start = state_at + 2;
    let tail = &body[content_start..end];
    if checked {
        if let Some(at) = completion_stamp_start(tail) {
            let keep = tail.trim_end_matches([' ', '\t']).len();
            body.replace_range(content_start + at..content_start + keep, "");
        }
    } else if completion_stamp_start(tail).is_none() {
        let date = crate::win32::local_date_time();
        let date = format!(" ✅ {:04}-{:02}-{:02}", date.year, date.month, date.day);
        body.insert_str(
            content_start + tail.trim_end_matches([' ', '\t']).len(),
            &date,
        );
    }
    body.replace_range(state_at..state_at + 1, if checked { " " } else { "x" });
    Some((note_pos, !checked))
}

// ---------- Snippets (`snippets.json`) ----------

#[derive(Debug, Serialize, Deserialize)]
struct SnippetDisk {
    id: Option<String>,
    name: Option<String>,
    keyword: Option<String>,
    template: Option<String>,
    text: Option<String>,
    #[serde(default)]
    shared: bool,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default, rename = "showConfirmation")]
    show_confirmation: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SnippetsFile {
    Wrapped { snippets: Vec<Value> },
    Legacy(Vec<Value>),
}

fn normalize_snippet(
    item: &Value,
    ids: &mut HashSet<String>,
) -> Option<(String, String, SnippetDisk)> {
    if !item.is_object() {
        return None;
    }
    let mut snippet = SnippetDisk::deserialize(item).ok()?;
    let name = snippet
        .name
        .take()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "無題".to_owned());
    let id = snippet
        .id
        .take()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| format!("name:{name}"));
    let mut unique = id.clone();
    let mut suffix = 2;
    while !ids.insert(unique.clone()) {
        unique = format!("{id}#{suffix}");
        suffix += 1;
    }
    Some((unique, name, snippet))
}

pub fn load_snippets(paths: &FridayPaths) -> Vec<SnippetEntry> {
    let Ok(text) = fs::read_to_string(paths.snippets_json()) else {
        return Vec::new();
    };
    let items = match serde_json::from_str(text.trim_start_matches('\u{FEFF}')) {
        Ok(SnippetsFile::Wrapped { snippets }) | Ok(SnippetsFile::Legacy(snippets)) => snippets,
        Err(_) => return Vec::new(),
    };
    let mut ids = HashSet::new();
    items
        .iter()
        .filter_map(|item| normalize_snippet(item, &mut ids))
        .map(|(id, name, s)| {
            let template = s.template.or(s.text).unwrap_or_default();
            let arguments = parse_placeholders(&template);
            SnippetEntry {
                id: ItemId(id),
                name,
                keyword: s.keyword,
                template,
                shared: s.shared,
                enabled: s.enabled,
                show_confirmation: s.show_confirmation,
                arguments,
            }
        })
        .collect()
}

pub fn save_snippets(paths: &FridayPaths, entries: &[SnippetEntry]) -> Result<(), String> {
    let path = paths.snippets_json();
    let mut raw = match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}'))
            .map_err(|e| e.to_string())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            serde_json::json!({"snippets": []})
        }
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_value::<SnippetsFile>(raw.clone()).map_err(|e| e.to_string())?;
    let items = match &mut raw {
        Value::Array(items) => items,
        Value::Object(object) => object
            .get_mut("snippets")
            .and_then(Value::as_array_mut)
            .expect("validated snippet wrapper"),
        _ => unreachable!("validated snippet document"),
    };
    let mut ids = HashSet::new();
    let mut originals = std::collections::HashMap::new();
    let mut invalid = Vec::new();
    for item in std::mem::take(items) {
        if let Some((id, _, _)) = normalize_snippet(&item, &mut ids) {
            originals.insert(id, item);
        } else if !item.is_null() {
            // Leave malformed definitions in the file so the user can repair them.
            invalid.push(item);
        }
    }
    *items = entries
        .iter()
        .map(|entry| {
            let mut item = originals
                .remove(&entry.id.0)
                .unwrap_or_else(|| serde_json::json!({}));
            item["id"] = Value::String(entry.id.0.clone());
            item["name"] = Value::String(entry.name.clone());
            item["keyword"] = serde_json::json!(entry.keyword);
            item["text"] = Value::String(entry.template.clone());
            if let Some(object) = item.as_object_mut() {
                object.remove("template");
            }
            item["shared"] = Value::Bool(entry.shared);
            item["enabled"] = Value::Bool(entry.enabled);
            item["showConfirmation"] = Value::Bool(entry.show_confirmation);
            item
        })
        .chain(invalid)
        .collect();
    let bytes = serde_json::to_vec_pretty(&raw).map_err(|error| error.to_string())?;
    write_atomic(&path, &bytes).map_err(|error| format!("スニペットを保存できません: {error}"))
}

// ---------- Usage & Learning (`usage.json`, `learning.json`) ----------

/// Files that could not be read nor moved aside this run: saving them would overwrite the
/// favourites and counts still inside with empty lists (C# `UsageStore.Protected`).
static PROTECTED_RECORDS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn records_protected(path: &Path) -> bool {
    PROTECTED_RECORDS
        .lock()
        .is_ok_and(|list| list.iter().any(|p| p == path))
}

/// Reads a usage or learning list (C# `UsageStore.Load`): a missing file is empty; a file held
/// briefly by antivirus is read again (5 × 100 ms); an unreadable one is moved to
/// `<name>.unreadable` so the next save does not destroy it, and if that fails saving is
/// stopped for this run. Rows that are `null` or fail `keep` are dropped instead of failing all.
fn load_records<T: serde::de::DeserializeOwned>(
    path: &Path,
    what: &str,
    keep: impl Fn(&T) -> bool,
) -> Vec<T> {
    let mut attempt = 1;
    let text = loop {
        match fs::read_to_string(path) {
            Ok(text) => break Ok(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(error) if attempt < 5 && error.kind() != io::ErrorKind::InvalidData => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(error) => break Err(error.to_string()),
        }
    };
    let parsed = text.and_then(|text| {
        serde_json::from_str::<Option<Vec<Value>>>(text.trim_start_matches('\u{FEFF}'))
            .map_err(|error| error.to_string())
    });
    match parsed {
        Ok(rows) => rows
            .unwrap_or_default()
            .into_iter()
            .filter_map(|row| serde_json::from_value::<T>(row).ok())
            .filter(|row| keep(row))
            .collect(),
        Err(error) => {
            let mut aside = path.as_os_str().to_owned();
            aside.push(".unreadable");
            let aside = PathBuf::from(aside);
            let note = match fs::rename(path, &aside) {
                Ok(()) => format!(
                    "（元のファイルは {} に残しました）",
                    aside.file_name().unwrap_or_default().to_string_lossy()
                ),
                Err(_) => {
                    if let Ok(mut list) = PROTECTED_RECORDS.lock() {
                        list.push(path.to_path_buf());
                    }
                    "（元のファイルを退けられないため、この起動では保存しません）".to_owned()
                }
            };
            crate::log_warn!("Friday: {what}を読めないため空から始めます{note}: {error}");
            Vec::new()
        }
    }
}

pub fn load_usage(paths: &FridayPaths) -> Vec<UsageRecord> {
    let mut records: Vec<UsageRecord> =
        load_records(&paths.usage_json(), "使用実績", |r: &UsageRecord| {
            !r.id.is_empty()
        });
    if let Some(old) = records.iter().position(|r| r.id == "friday:switcher") {
        let mut old = records.remove(old);
        let canonical = friday_core::window_switch::COMMAND_ID;
        if let Some(record) = records.iter_mut().find(|r| r.id == canonical) {
            record.pinned |= old.pinned;
            record.uses = record.uses.saturating_add(old.uses);
            record.last_used_unix = record.last_used_unix.max(old.last_used_unix);
        } else {
            old.id = canonical.to_owned();
            records.push(old);
        }
    }
    records
}

pub fn save_usage(paths: &FridayPaths, records: &[UsageRecord]) -> std::io::Result<()> {
    if records_protected(&paths.usage_json()) {
        return Ok(());
    }
    let json = serde_json::to_vec(records).map_err(std::io::Error::other)?;
    write_atomic(&paths.usage_json(), &json)
}

/// Reads local positions with uppercase monitor keys. Missing or unreadable data starts empty.
pub fn load_palette_positions(paths: &FridayPaths) -> BTreeMap<String, PalettePosition> {
    let text = match fs::read_to_string(paths.palette_positions_path()) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(error) => {
            crate::log_warn!("Friday palette positions: {error}");
            return BTreeMap::new();
        }
    };
    match serde_json::from_str::<Option<StoredPalettePositions>>(
        text.trim_start_matches('\u{feff}'),
    ) {
        Ok(positions) => positions.map_or_else(BTreeMap::new, |positions| positions.0),
        Err(error) => {
            crate::log_warn!("Friday palette positions: {error}");
            BTreeMap::new()
        }
    }
}

struct StoredPalettePositions(BTreeMap<String, PalettePosition>);

impl<'de> Deserialize<'de> for StoredPalettePositions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PositionsVisitor;

        impl<'de> serde::de::Visitor<'de> for PositionsVisitor {
            type Value = StoredPalettePositions;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of monitor names to palette positions")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut positions = BTreeMap::new();
                // Normalize in JSON order so the last spelling wins as in Old Friday.
                while let Some((key, position)) =
                    map.next_entry::<String, Option<PalettePosition>>()?
                {
                    if let Some(position) = position {
                        positions.insert(key.to_uppercase(), position);
                    }
                }
                Ok(StoredPalettePositions(positions))
            }
        }
        deserializer.deserialize_map(PositionsVisitor)
    }
}

/// Atomically replaces the complete per-monitor position map.
pub fn save_palette_positions(
    paths: &FridayPaths,
    positions: &BTreeMap<String, PalettePosition>,
) -> io::Result<()> {
    if positions
        .values()
        .any(|position| !position.x.is_finite() || !position.y.is_finite())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "palette coordinates must be finite",
        ));
    }
    let positions: BTreeMap<_, _> = positions
        .iter()
        .map(|(key, position)| (key.to_uppercase(), position))
        .collect();
    write_atomic(
        &paths.palette_positions_path(),
        &serde_json::to_vec_pretty(&positions)?,
    )
}

/// Removes the local position file in a single filesystem operation.
pub fn clear_palette_positions(paths: &FridayPaths) -> io::Result<()> {
    match fs::remove_file(paths.palette_positions_path()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn load_learning(paths: &FridayPaths) -> Vec<LearningRecord> {
    load_records(&paths.learning_json(), "学習", |r: &LearningRecord| {
        !r.item_key.is_empty()
    })
}

pub fn save_learning(paths: &FridayPaths, records: &[LearningRecord]) -> std::io::Result<()> {
    if records_protected(&paths.learning_json()) {
        return Ok(());
    }
    let json = serde_json::to_vec(records).map_err(std::io::Error::other)?;
    write_atomic(&paths.learning_json(), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_settings_create_a_profile_once() {
        let root = crate::tests::temp_root("new-settings");
        let paths = FridayPaths::from_root(&root);
        let loaded = LoadedSettings::load(&paths);
        assert!(loaded.created);
        assert!(!loaded.parse_failed);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.path, paths.settings_json());
        assert_eq!(loaded.registered_folders.len(), 1);
        assert_eq!(loaded.registered_folders[0].path, root.to_string_lossy());
        assert_eq!(loaded.registered_folders[0].max_depth, 6);
        assert_eq!(loaded.quicklinks.len(), 1);
        assert_eq!(loaded.quicklinks[0].name, "Friday 設定ファイル");
        assert_eq!(loaded.quicklinks[0].path, loaded.path.to_string_lossy());
        assert_eq!(loaded.quicklinks[0].alias, "settings");
        // C# `CreateDefault` values (audit M27).
        assert_eq!(loaded.settings.theme, ThemeMode::System);
        assert_eq!(loaded.settings.acrylic_opacity, 50.0);
        assert!(!loaded.settings.snippets_enabled);
        assert!(!loaded.settings.calculator_grouping);
        assert!(!loaded.settings.ai_enabled);
        assert!(loaded.settings.start_with_windows);
        let bytes = fs::read(&loaded.path).unwrap();
        let reloaded = LoadedSettings::load(&paths);
        assert!(!reloaded.created);
        assert_eq!(reloaded.settings, loaded.settings);
        assert_eq!(reloaded.raw, loaded.raw);
        assert_eq!(fs::read(&loaded.path).unwrap(), bytes);
        assert_eq!(
            create_settings(&loaded.path, &Map::new())
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&loaded.path).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wrong_typed_settings_keep_defaults_and_block_saving() {
        let root = crate::tests::temp_root("wrong-settings-types");
        let paths = FridayPaths::from_root(&root);
        for (json, location) in [
            (
                serde_json::json!({"hotkey":42,"theme":"Light","futureKey":7}),
                "settings.hotkey",
            ),
            (serde_json::json!({"notes":false}), "settings.notes"),
            (
                serde_json::json!({"notes":{"taskInbox":[]}}),
                "settings.notes.taskInbox",
            ),
            (
                serde_json::json!({"commands":[{"name":"Test","file":false}]}),
                "settings.commands[0].file",
            ),
        ] {
            let bytes = serde_json::to_vec(&json).unwrap();
            write_atomic(&paths.settings_json(), &bytes).unwrap();
            let mut loaded = LoadedSettings::load(&paths);
            assert!(!loaded.created);
            assert!(loaded.parse_failed);
            assert!(loaded.warning.as_ref().unwrap().contains(location));
            assert_eq!(loaded.settings.theme, ThemeMode::Dark);
            assert_eq!(loaded.settings.palette_hotkey, "Alt+Space");
            assert_eq!(Value::Object(loaded.raw.clone()), json);
            let snapshot = loaded.settings.clone();
            assert_eq!(
                loaded.save(&paths, &snapshot).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(fs::read(&loaded.path).unwrap(), bytes);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn empty_task_inboxes_use_the_default() {
        let root = crate::tests::temp_root("empty-task-inbox");
        let paths = FridayPaths::from_root(&root);
        for inbox in [Value::Null, Value::from(""), Value::from(" \t\u{3000}")] {
            let json = serde_json::json!({"notes":{"taskInbox":inbox,"future":false}});
            write_atomic(&paths.settings_json(), &serde_json::to_vec(&json).unwrap()).unwrap();
            let mut loaded = LoadedSettings::load(&paths);
            assert_eq!(loaded.settings.notes_task_inbox, "タスク");
            let snapshot = loaded.settings.clone();
            loaded.save(&paths, &snapshot).unwrap();
            assert_eq!(loaded.raw["notes"]["future"], false);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn personal_commands_keep_the_first_exact_name() {
        let root = crate::tests::temp_root("personal-command-names");
        let paths = FridayPaths::from_root(&root);
        let json = serde_json::json!({"commands":[
            {"name":"same","file":""},
            {"name":"same","file":"first.exe"},
            {"name":"same","file":"second.exe"},
            {"name":"Same","file":"case.exe"},
            {"name":" same ","file":"spacing.exe"},
            {"name":"other","file":"disabled.exe","enabled":false},
            {"name":"other","file":"enabled.exe"},
        ]});
        write_atomic(&paths.settings_json(), &serde_json::to_vec(&json).unwrap()).unwrap();
        let loaded = LoadedSettings::load(&paths);
        assert_eq!(
            loaded
                .commands
                .iter()
                .filter(|cmd| cmd.enabled)
                .map(|cmd| cmd.command.as_str())
                .collect::<Vec<_>>(),
            ["first.exe", "case.exe", "spacing.exe", "enabled.exe"]
        );
        assert_eq!(loaded.raw["commands"], json["commands"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_usage_is_set_aside_and_bad_rows_dropped() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("usage-aside"));
        write_atomic(&paths.usage_json(), b"{broken").unwrap();
        assert!(load_usage(&paths).is_empty());
        assert!(!paths.usage_json().exists());
        let mut aside = paths.usage_json().into_os_string();
        aside.push(".unreadable");
        assert_eq!(fs::read(aside).unwrap(), b"{broken");
        write_atomic(
            &paths.usage_json(),
            br#"[null,{"id":"","uses":1,"last_used_unix":null,"pinned":false},
                {"id":"app:x","uses":2,"last_used_unix":null,"pinned":true}]"#,
        )
        .unwrap();
        let rows = load_usage(&paths);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "app:x");
        fs::remove_dir_all(&paths.roaming).ok();
        fs::remove_dir_all(&paths.local).ok();
    }

    #[test]
    fn window_settings_round_trip_the_csharp_profile() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("window-profile"));
        write_atomic(
            &paths.settings_json(),
            br#"{
                "navigation":{"enabled":true,"switchWindowsHotkey":"Alt+F18","switchAppWindowsHotkey":"Alt+F19"},
                "windowManagement":{"enabled":true,"showInLauncher":false,"gap":40,"cycle":"displays",
                    "hotkeys":{"left-half":"Ctrl+Alt+Left","restore":"Ctrl+Alt+F20"},"extra":"preserved"}
            }"#,
        )
        .unwrap();
        let mut loaded = LoadedSettings::load(&paths);
        assert_eq!(loaded.settings.switcher_app_hotkey, "Alt+F19");
        assert_eq!(loaded.settings.window_cycle_mode, WindowCycleMode::Displays);
        assert_eq!(loaded.settings.window_gap, 32);
        assert!(!loaded.settings.window_management_show_in_launcher);
        assert_eq!(
            loaded.settings.window_management_hotkeys["left-half"],
            "Ctrl+Alt+Left"
        );
        loaded.settings.window_management_hotkeys.remove("restore");
        loaded.settings.window_gap = 7;
        let settings = loaded.settings.clone();
        loaded.save(&paths, &settings).unwrap();
        let saved = LoadedSettings::load(&paths);
        assert_eq!(saved.settings, loaded.settings);
        assert_eq!(saved.raw["windowManagement"]["extra"], "preserved");
        assert!(
            saved.raw["windowManagement"]["hotkeys"]
                .get("restore")
                .is_none()
        );
    }

    /// Lists the browsers registered on this PC (run by hand: depends on this PC).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn lists_registered_browsers_on_this_pc() {
        let browsers = crate::win32::registered_browsers();
        eprintln!("{browsers:?}");
        assert!(!browsers.is_empty());
    }

    #[test]
    fn quick_ai_tab_is_off_until_enabled_and_round_trips() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("quick-ai-tab"));
        write_atomic(&paths.settings_json(), br#"{"ai":{"enabled":true}}"#).unwrap();
        let mut loaded = LoadedSettings::load(&paths);
        assert!(!loaded.settings.ai_quick_ask_tab, "off by default");
        assert!(!loaded.parse_failed && loaded.warning.is_none());
        loaded.settings.ai_quick_ask_tab = true;
        let settings = loaded.settings.clone();
        loaded.save(&paths, &settings).unwrap();
        let saved = LoadedSettings::load(&paths);
        assert!(saved.settings.ai_quick_ask_tab);
        assert_eq!(saved.raw["ai"]["quickAskTab"], true);
        assert_eq!(saved.raw["ai"]["enabled"], true, "neighbours are kept");
        assert!(saved.warning.is_none(), "the key is in the settings schema");
    }

    #[test]
    fn fallbacks_and_browser_round_trip_like_csharp() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("fallbacks-browser"));
        write_atomic(
            &paths.settings_json(),
            br#"{"browser":"Firefox-308046B0AF4A39CB"}"#,
        )
        .unwrap();
        let mut loaded = LoadedSettings::load(&paths);
        assert_eq!(
            loaded.settings.browser.as_deref(),
            Some("Firefox-308046B0AF4A39CB")
        );
        assert!(loaded.raw.get("fallbacks").is_none());
        loaded.settings.browser = None;
        loaded.settings.fallbacks_order = vec!["ai".into(), "web".into()];
        loaded.settings.fallbacks_disabled = vec!["web".into(), "files".into()];
        let settings = loaded.settings.clone();
        loaded.save(&paths, &settings).unwrap();
        let saved = LoadedSettings::load(&paths);
        assert!(
            saved.raw.get("browser").is_none(),
            "C# omits the key for the default"
        );
        assert_eq!(saved.settings.browser, None);
        assert_eq!(saved.settings.fallbacks_order, ["ai", "web"]);
        assert_eq!(
            saved.raw["fallbacks"]["disabled"],
            serde_json::json!(["files", "web"])
        );
    }

    #[test]
    fn shared_definition_files_round_trip() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("shared-files"));
        write_atomic(
            &paths.settings_json(),
            br#"{"sharedDefinitionFiles":[" W:\\a.json ","",null],"loadSharedDefinitions":false}"#,
        )
        .unwrap();
        let mut loaded = LoadedSettings::load(&paths);
        assert_eq!(loaded.settings.shared_definition_files, [r"W:\a.json"]);
        assert!(!loaded.settings.shared_definitions_enabled);
        loaded
            .settings
            .shared_definition_files
            .push(r"X:\b.json".into());
        let settings = loaded.settings.clone();
        loaded.save(&paths, &settings).unwrap();
        assert_eq!(
            LoadedSettings::load(&paths).raw["sharedDefinitionFiles"],
            serde_json::json!([r"W:\a.json", r"X:\b.json"])
        );
    }

    #[test]
    fn applications_keep_unknown_keys_and_drop_empty_aliases() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("applications"));
        write_atomic(
            &paths.settings_json(),
            r#"{"applications":{"hidden":["app:a","app:a"],"aliases":{"app:b":[" b ","B",""],"app:c":null},"future":1}}"#.as_bytes(),
        )
        .unwrap();
        let mut loaded = LoadedSettings::load(&paths);
        assert_eq!(loaded.settings.applications_hidden, ["app:a"]);
        assert_eq!(loaded.settings.applications_aliases["app:b"], ["b"]);
        assert!(loaded.settings.applications_aliases["app:c"].is_empty());
        let settings = loaded.settings.clone();
        loaded.save(&paths, &settings).unwrap();
        let saved = LoadedSettings::load(&paths);
        assert_eq!(saved.raw["applications"]["future"], 1);
        assert_eq!(
            saved.raw["applications"]["aliases"],
            serde_json::json!({"app:b":["b"]})
        );
    }

    #[test]
    fn switcher_command_keeps_favorites_from_the_earlier_rust_id() {
        let paths = FridayPaths::from_root(crate::tests::temp_root("switcher-usage"));
        let id = friday_core::window_switch::COMMAND_ID;
        let records = [
            UsageRecord {
                id: "friday:switcher".into(),
                uses: 3,
                last_used_unix: Some(8),
                pinned: true,
            },
            UsageRecord {
                id: id.into(),
                uses: 9,
                last_used_unix: Some(21),
                pinned: false,
            },
        ];
        save_usage(&paths, &records).unwrap();
        assert_eq!(
            load_usage(&paths),
            [UsageRecord {
                id: id.into(),
                uses: 12,
                last_used_unix: Some(21),
                pinned: true,
            }]
        );
    }

    #[test]
    fn palette_positions_roundtrip_normalizes_monitor_names_and_reads_old_json() {
        let root = crate::tests::temp_root("palette-positions");
        let paths = FridayPaths::from_root(&root);
        let file = paths.palette_positions_path();
        assert_eq!(file, paths.local.join("palette-positions.json"));
        assert!(load_palette_positions(&paths).is_empty());
        write_atomic(
            &file,
            br#"{
            "display1":{"x":10,"y":20,"centered":true},
            "DISPLAY1":{"x":-12.5,"y":50},
            "display2":{"x":0,"y":0,"centered":true},
            "ignore":null
        }"#,
        )
        .unwrap();
        let positions = load_palette_positions(&paths);
        assert_eq!(
            positions["DISPLAY1"],
            PalettePosition {
                x: -12.5,
                y: 50.0,
                centered: false
            }
        );
        assert!(positions["DISPLAY2"].centered);
        assert_eq!(positions.len(), 2);

        save_palette_positions(
            &paths,
            &BTreeMap::from([("display1".to_owned(), positions["DISPLAY1"])]),
        )
        .unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({"DISPLAY1": {"x":-12.5, "y":50.0, "centered":false}})
        );
        assert_eq!(
            load_palette_positions(&paths),
            BTreeMap::from([("DISPLAY1".to_owned(), positions["DISPLAY1"])])
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corrupt_palette_positions_recover_and_clear_is_idempotent() {
        let root = crate::tests::temp_root("corrupt-palette-positions");
        let paths = FridayPaths::from_root(&root);
        let file = paths.palette_positions_path();
        for corrupt in [b"{broken".as_slice(), br#"{"DISPLAY1":{"x":"bad","y":10}}"#] {
            write_atomic(&file, corrupt).unwrap();
            assert!(load_palette_positions(&paths).is_empty());
            assert_eq!(fs::read(&file).unwrap(), corrupt);
        }
        let positions = BTreeMap::from([(
            "DISPLAY1".to_owned(),
            PalettePosition {
                x: 1.0,
                y: 2.0,
                centered: true,
            },
        )]);
        save_palette_positions(&paths, &positions).unwrap();
        assert_eq!(load_palette_positions(&paths), positions);
        let mut invalid = positions.clone();
        invalid.get_mut("DISPLAY1").unwrap().x = f64::NAN;
        assert_eq!(
            save_palette_positions(&paths, &invalid).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
        );
        assert_eq!(load_palette_positions(&paths), positions);
        clear_palette_positions(&paths).unwrap();
        clear_palette_positions(&paths).unwrap();
        assert!(!file.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn update_settings_roundtrip_preserves_unknown_fields() {
        let root = crate::tests::temp_root("update-settings");
        let paths = FridayPaths::from_root(&root);
        let file = paths.settings_json();
        assert!(
            LoadedSettings::load(&paths)
                .settings
                .update_check_automatically
        );
        write_atomic(
            &file,
            br#"{"update":{"checkAutomatically":false,"feed":"legacy","future":{"keep":1}},"unknown":true}"#,
        )
        .unwrap();
        let mut settings = LoadedSettings::load(&paths);
        let mut snapshot = settings.settings.clone();
        assert!(!snapshot.update_check_automatically);
        snapshot.update_check_automatically = true;
        settings.save(&paths, &snapshot).unwrap();
        let json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(json["update"]["checkAutomatically"], true);
        assert_eq!(json["update"]["feed"], "legacy");
        assert_eq!(json["update"]["future"]["keep"], 1);
        assert_eq!(json["unknown"], true);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tile_launcher_click_settings_use_old_friday_json_keys_and_defaults() {
        let root = crate::tests::temp_root("tile-launcher-click-settings");
        let paths = FridayPaths::from_root(&root);
        let file = paths.settings_json();
        let defaults = LoadedSettings::load(&paths).settings;
        assert!(defaults.tile_desktop_double_click);
        assert!(defaults.tile_open_at_cursor);
        write_atomic(&file, br#"{"tileLauncher":{"desktopDoubleClick":false,"openAtCursor":false,"future":{"keep":1}},"unknown":true}"#).unwrap();
        let mut settings = LoadedSettings::load(&paths);
        assert!(!settings.settings.tile_desktop_double_click);
        assert!(!settings.settings.tile_open_at_cursor);
        let mut snapshot = settings.settings.clone();
        snapshot.tile_desktop_double_click = true;
        settings.save(&paths, &snapshot).unwrap();
        let json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(json["tileLauncher"]["desktopDoubleClick"], true);
        assert_eq!(json["tileLauncher"]["openAtCursor"], false);
        assert_eq!(json["tileLauncher"]["future"]["keep"], 1);
        assert_eq!(json["unknown"], true);
        let reloaded = LoadedSettings::load(&paths).settings;
        assert!(reloaded.tile_desktop_double_click);
        assert!(!reloaded.tile_open_at_cursor);
        fs::remove_dir_all(root).unwrap();
    }

    /// C# `TileWindow._readOnly`: an existing tiles.json that does not parse is reported and
    /// never overwritten; a missing one is just empty, not read-only.
    #[test]
    fn unreadable_tiles_json_is_read_only_and_kept() {
        let root = crate::tests::temp_root("tiles-read-only");
        let paths = FridayPaths::from_root(&root);
        assert!(
            !tiles_file_unreadable(&paths),
            "a missing file is not read-only"
        );
        let broken = b"{ \"Pages\": [ broken";
        write_atomic(&paths.tiles_json(), broken).unwrap();
        assert!(tiles_file_unreadable(&paths));
        let tabs = load_tiles(&paths);
        assert!(save_tiles(&paths, &tabs).is_err());
        assert_eq!(fs::read(paths.tiles_json()).unwrap(), broken);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn locked_second_backup_file_rolls_back_the_first_replacement() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = crate::tests::temp_root("backup-rollback");
        let paths = FridayPaths::from_root(&root);
        let settings = br#"{"theme":"Light"}"#;
        let tiles = br#"{"Pages":[]}"#;
        write_atomic(&paths.settings_json(), settings).unwrap();
        write_atomic(&paths.tiles_json(), tiles).unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(paths.tiles_json())
            .unwrap();
        let updates = vec![
            (paths.settings_json(), serde_json::json!({"theme":"Dark"})),
            (
                paths.tiles_json(),
                serde_json::json!({"Pages":[{"Name":"New"}]}),
            ),
        ];
        assert!(write_backup_updates(&paths, updates).is_err());
        assert_eq!(fs::read(paths.settings_json()).unwrap(), settings);
        assert_eq!(fs::read(paths.tiles_json()).unwrap(), tiles);
        assert!(!paths.roaming.join(IMPORT_JOURNAL).exists());
        drop(locked);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restart_rolls_back_partially_installed_backup_files() {
        let root = crate::tests::temp_root("backup-recovery");
        let paths = FridayPaths::from_root(&root);
        let initial = br#"{"theme":"Light"}"#;
        write_atomic(&paths.settings_json(), initial).unwrap();
        let updates = vec![
            (paths.settings_json(), serde_json::json!({"theme":"Dark"})),
            (paths.tiles_json(), serde_json::json!({"Pages":[]})),
        ];
        let journal = backup_snapshot(&paths, &updates).unwrap();
        write_atomic(&paths.roaming.join(IMPORT_JOURNAL), &journal).unwrap();
        for (target, value) in &updates {
            write_atomic(target, &serde_json::to_vec(value).unwrap()).unwrap();
        }
        let backend = crate::RealBackend::start_in(paths.clone(), false);
        assert_eq!(fs::read(paths.settings_json()).unwrap(), initial);
        assert!(!paths.tiles_json().exists());
        assert!(!paths.roaming.join(IMPORT_JOURNAL).exists());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn markdown_tasks_preserve_line_endings_and_skip_only_valid_fences() {
        let body = "# **仕分け**\r\n    ```\r\n+\t[ ]\t仕入れ  \r\n  ~~~\n+ [ ] hidden\r\n    ~~~\r\n* [ ] still hidden\n   ~~~\r\n- [ ]";
        let body = body.to_owned();
        let mut notes = vec![NoteDocument {
            id: "note".to_owned(),
            title: "無題 2".to_owned(),
            body: body.clone(),
            updated_label: String::new(),
            read_error: None,
            stamp: None,
        }];
        let tasks = extract_tasks(&notes);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].text, "仕入れ");
        assert_eq!(tasks[0].note_title, "仕分け");
        assert!(tasks[1].text.is_empty());
        for task in &tasks {
            assert_eq!(toggle_task_in_notes(&mut notes, &task.id), Some((0, true)));
        }
        assert!(notes[0].body.contains("+\t[x]\t仕入れ ✅ "));
        assert!(notes[0].body.ends_with(|ch: char| ch.is_ascii_digit()));
        assert_eq!(extract_tasks(&notes)[1].text, "");
        for task in &tasks {
            assert_eq!(toggle_task_in_notes(&mut notes, &task.id), Some((0, false)));
        }
        assert_eq!(notes[0].body, body);
    }

    #[test]
    fn note_filenames_handle_case_insensitive_directory_collisions_and_devices() {
        let root = crate::tests::temp_root("notes-win32-filenames");
        fs::create_dir_all(root.join("MEETING.MD")).unwrap();
        let mut note = NoteDocument {
            id: String::new(),
            title: ". Meeting .".to_owned(),
            body: String::new(),
            updated_label: String::new(),
            read_error: None,
            stamp: None,
        };
        save_note(&root, &mut note).unwrap();
        assert_eq!(Path::new(&note.id), root.join("Meeting 2.md"));
        note.id.clear();
        note.title = " CON.other. ".to_owned();
        save_note(&root, &mut note).unwrap();
        assert_eq!(Path::new(&note.id), root.join("_CON.other.md"));
        note.id.clear();
        note.title = "😀".repeat(400);
        save_note(&root, &mut note).unwrap();
        let name = Path::new(&note.id).file_name().unwrap().to_str().unwrap();
        assert!(name.ends_with(".md") && name.encode_utf16().count() <= 200);
        assert!(std::path::Path::new(&note.id).is_file());
        fs::remove_dir_all(root).unwrap();
    }
}

/// C# `SearchEngine` names (audit M26). C# rejects the whole settings file on an engine name it
/// does not know, so the older Rust value `Yahoo` becomes `YahooJapan` and anything unknown becomes
/// `Google` before it can be written back.
pub(crate) fn canonical_search_engine(engine: &str) -> &'static str {
    match engine.trim().to_ascii_lowercase().as_str() {
        "bing" => "Bing",
        "duckduckgo" | "ddg" => "DuckDuckGo",
        "yahoo" | "yahoojapan" => "YahooJapan",
        "custom" => "Custom",
        _ => "Google",
    }
}

#[cfg(test)]
mod search_engine_tests {
    use super::canonical_search_engine;

    #[test]
    fn engines_are_written_with_csharp_names() {
        assert_eq!(canonical_search_engine("Yahoo"), "YahooJapan");
        assert_eq!(canonical_search_engine("yahoojapan"), "YahooJapan");
        assert_eq!(canonical_search_engine("duckduckgo"), "DuckDuckGo");
        assert_eq!(canonical_search_engine("Custom"), "Custom");
        assert_eq!(canonical_search_engine("Baidu"), "Google");
    }
}
