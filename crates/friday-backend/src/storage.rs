//! Safe, schema-preserving atomic persistence for Friday's roaming & local files:
//! - `settings.json` (preserves all unknown keys from Old Friday)
//! - `tiles.json` (PascalCase `Pages`/`Slots` compatible with Old Friday)
//! - `notes/*.md` (+ live Markdown checkbox `- [ ]` / `- [x]` task scanning & toggling)
//! - `snippets.json`
//! - `usage.json` & `learning.json` (direct `friday_search` format)

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use friday_core::models::{
    ItemId, NoteDocument, SnippetEntry, TaskEntry, TileSize, TileSlot, TileTab,
};
use friday_core::settings::{
    DarkPalette, FridaySettings, InterfaceSize, LightPalette, SurfaceMaterial, ThemeMode,
    WindowMode,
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
    pub name: String,
    pub path: String,
    pub alias: String,
}

/// Custom command entry read from `settings.json`.
#[derive(Clone, Debug)]
pub struct CommandConfig {
    pub name: String,
    pub command: String,
    pub alias: String,
}

/// Loaded `settings.json` with preserved raw JSON map so saving never drops Old Friday fields.
#[derive(Clone, Debug)]
pub struct LoadedSettings {
    pub settings: FridaySettings,
    pub raw: Map<String, Value>,
    pub registered_folders: Vec<RegisteredFolder>,
    pub quicklinks: Vec<QuicklinkConfig>,
    pub commands: Vec<CommandConfig>,
    pub web_search_engine: String,
    pub notes_folder: Option<PathBuf>,
    pub window_gap: i32,
    pub ai: AiConfig,
}

impl LoadedSettings {
    pub fn load(paths: &FridayPaths) -> Self {
        let raw: Map<String, Value> = fs::read_to_string(paths.settings_json())
            .ok()
            .and_then(|txt| serde_json::from_str::<Value>(txt.trim_start_matches('\u{FEFF}')).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();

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
                "medium" => InterfaceSize::Medium,
                "large" => InterfaceSize::Large,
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
        if let Some(b) = raw.get("paletteDraggable").and_then(Value::as_bool) {
            s.palette_draggable = b;
        }
        if let Some(sec) = raw.get("popToRootSeconds").and_then(Value::as_u64) {
            s.pop_to_root_seconds = sec as u32;
        }
        if let Some(b) = raw.get("reducedMotion").and_then(Value::as_bool) {
            s.reduced_motion = b;
        }
        if let Some(b) = nested_bool(&raw, "clipboard", "enabled") {
            s.clipboard_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "snippets", "enabled") {
            s.snippets_enabled = b;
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
        if let Some(b) = nested_bool(&raw, "navigation", "enabled") {
            s.navigation_enabled = b;
        }
        if let Some(b) = nested_bool(&raw, "ai", "enabled") {
            s.ai_enabled = b;
        }
        if let Some(b) = raw.get("loadSharedDefinitions").and_then(Value::as_bool) {
            s.shared_definitions_enabled = b;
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
                    .filter_map(|v| {
                        let name = v.get("name")?.as_str()?.trim();
                        let path = v.get("path")?.as_str()?.trim();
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
                arr.iter()
                    .filter_map(|v| {
                        let name = v.get("name")?.as_str()?.trim();
                        let command = v.get("command").or_else(|| v.get("path"))?.as_str()?.trim();
                        if name.is_empty() || command.is_empty() {
                            return None;
                        }
                        let alias = v
                            .get("alias")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_owned();
                        Some(CommandConfig {
                            name: name.to_owned(),
                            command: command.to_owned(),
                            alias,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let web_search_engine = raw
            .get("webSearch")
            .and_then(|v| v.get("engine"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Google")
            .to_owned();

        let notes_folder = raw
            .get("notes")
            .and_then(|v| v.get("folder"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let window_gap = raw
            .get("windowManagement")
            .and_then(|v| v.get("gap"))
            .and_then(Value::as_i64)
            .unwrap_or(8)
            .clamp(0, 64) as i32;
        s.window_gap = window_gap;
        s.web_search_engine = web_search_engine.clone();

        let ai = AiConfig::from_raw(&raw);
        s.ai_default_provider = ai.default_provider.clone();

        Self {
            settings: s,
            raw,
            registered_folders,
            quicklinks,
            commands,
            web_search_engine,
            notes_folder,
            window_gap,
            ai,
        }
    }

    /// Merges `settings` back into `self.raw` (preserving unknown fields) and writes atomically.
    pub fn save(&mut self, paths: &FridayPaths, s: &FridaySettings) -> std::io::Result<()> {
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
                    InterfaceSize::Medium => "Medium",
                    InterfaceSize::Large => "Large",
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
        self.raw.insert(
            "paletteDraggable".to_owned(),
            Value::Bool(s.palette_draggable),
        );
        self.raw.insert(
            "popToRootSeconds".to_owned(),
            Value::from(s.pop_to_root_seconds),
        );
        self.raw
            .insert("reducedMotion".to_owned(), Value::Bool(s.reduced_motion));
        set_nested_bool(&mut self.raw, "clipboard", "enabled", s.clipboard_enabled);
        set_nested_bool(&mut self.raw, "snippets", "enabled", s.snippets_enabled);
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
        set_nested_bool(&mut self.raw, "navigation", "enabled", s.navigation_enabled);
        set_nested_bool(&mut self.raw, "ai", "enabled", s.ai_enabled);
        set_nested_str(&mut self.raw, "notes", "hotkey", &s.notes_hotkey);
        set_nested_str(
            &mut self.raw,
            "navigation",
            "switchWindowsHotkey",
            &s.switcher_hotkey,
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
            i64::from(s.window_gap.clamp(0, 64)),
        );
        set_nested_str(&mut self.raw, "webSearch", "engine", &s.web_search_engine);
        self.window_gap = s.window_gap.clamp(0, 64);
        self.web_search_engine = s.web_search_engine.clone();
        self.ai.default_provider = s.ai_default_provider.clone();
        self.ai.write_to_raw(&mut self.raw);

        let folders_json: Vec<Value> = self
            .registered_folders
            .iter()
            .map(|f| {
                serde_json::json!({
                    "path": f.path,
                    "maxDepth": f.max_depth,
                })
            })
            .collect();
        self.raw
            .insert("registeredFolders".to_owned(), Value::Array(folders_json));

        self.raw.insert(
            "loadSharedDefinitions".to_owned(),
            Value::Bool(s.shared_definitions_enabled),
        );

        let json = serde_json::to_vec_pretty(&Value::Object(self.raw.clone()))
            .map_err(std::io::Error::other)?;
        write_atomic(&paths.settings_json(), &json)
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

/// Exports `settings.json`, `tiles.json`, and `snippets.json` into a single atomic JSON backup
/// file under `paths.roaming/friday-backup.json`.
pub fn export_backup_bundle(paths: &FridayPaths) -> Result<PathBuf, String> {
    let read_json = |p: PathBuf| -> Value {
        fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{FEFF}')).ok())
            .unwrap_or(Value::Null)
    };
    let bundle = serde_json::json!({
        "format": "friday-backup-v1",
        "exportedAtUnix": crate::paths::now_unix(),
        "settings": read_json(paths.settings_json()),
        "tiles": read_json(paths.tiles_json()),
        "snippets": read_json(paths.snippets_json()),
    });
    let dest = paths.roaming.join("friday-backup.json");
    let bytes = serde_json::to_vec_pretty(&bundle)
        .map_err(|e| format!("バックアップの生成に失敗しました: {e}"))?;
    write_atomic(&dest, &bytes).map_err(|e| format!("バックアップの保存に失敗しました: {e}"))?;
    Ok(dest)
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
    let Ok(text) = fs::read_to_string(paths.tiles_json()) else {
        return default_tile_tabs();
    };
    let Ok(file) = serde_json::from_str::<TilesFile>(&text) else {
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
                        let is_dir = sl.folder.unwrap_or_else(|| Path::new(&sl.path).is_dir());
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

pub fn save_tiles(paths: &FridayPaths, tabs: &[TileTab]) -> std::io::Result<()> {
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

pub fn notes_dir(paths: &FridayPaths, override_dir: Option<&Path>) -> PathBuf {
    override_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| paths.default_notes_dir())
}

pub fn load_notes(dir: &Path) -> Vec<NoteDocument> {
    let now = now_unix();
    let mut entries: Vec<(i64, NoteDocument)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            {
                continue;
            }
            let Ok(body) = fs::read_to_string(&path) else {
                continue;
            };
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("無題")
                .to_owned();
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(now);
            let (updated_label, _) = format_relative_time(modified, now);
            entries.push((
                modified,
                NoteDocument {
                    id: path.to_string_lossy().into_owned(),
                    title,
                    body,
                    updated_label,
                },
            ));
        }
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut notes: Vec<NoteDocument> = entries.into_iter().map(|(_, doc)| doc).collect();
    if notes.is_empty() {
        let default_path = dir.join("無題.md");
        notes.push(NoteDocument {
            id: default_path.to_string_lossy().into_owned(),
            title: "無題".to_owned(),
            body: String::new(),
            updated_label: "新規".to_owned(),
        });
    }
    notes
}

pub fn save_note(dir: &Path, note: &NoteDocument) -> std::io::Result<()> {
    let path = if Path::new(&note.id).extension().is_some() {
        PathBuf::from(&note.id)
    } else {
        let safe_title: String = note
            .title
            .chars()
            .map(|c| {
                if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let stem = if safe_title.trim().is_empty() {
            "無題".to_owned()
        } else {
            safe_title.trim().to_owned()
        };
        dir.join(format!("{stem}.md"))
    };
    write_atomic(&path, note.body.as_bytes())
}

/// Extracts all Markdown `- [ ]` and `- [x]` checkbox tasks across all notes.
pub fn extract_tasks(notes: &[NoteDocument]) -> Vec<TaskEntry> {
    let mut tasks = Vec::new();
    for note in notes {
        for (line_idx, raw_line) in note.body.lines().enumerate() {
            let trimmed = raw_line.trim_start();
            let (completed, rest) = if let Some(r) = trimmed.strip_prefix("- [ ] ") {
                (false, r)
            } else if let Some(r) = trimmed
                .strip_prefix("- [x] ")
                .or_else(|| trimmed.strip_prefix("- [X] "))
            {
                (true, r)
            } else {
                continue;
            };
            let text = rest.trim().to_owned();
            if text.is_empty() {
                continue;
            }
            tasks.push(TaskEntry {
                id: ItemId::from(format!("task:{}#{line_idx}", note.id).as_str()),
                text,
                completed,
                due_label: None,
                note_id: note.id.clone(),
                note_title: note.title.clone(),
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
    let mut lines: Vec<String> = notes[note_pos]
        .body
        .lines()
        .map(ToOwned::to_owned)
        .collect();
    let line = lines.get_mut(line_idx)?;
    let new_state = if let Some(pos) = line.find("- [ ] ") {
        line.replace_range(pos..pos + 6, "- [x] ");
        true
    } else {
        let pos = line.find("- [x] ").or_else(|| line.find("- [X] "))?;
        line.replace_range(pos..pos + 6, "- [ ] ");
        false
    };
    let trailing_nl = notes[note_pos].body.ends_with('\n');
    let mut rebuilt = lines.join("\n");
    if trailing_nl {
        rebuilt.push('\n');
    }
    notes[note_pos].body = rebuilt;
    Some((note_pos, new_state))
}

// ---------- Snippets (`snippets.json`) ----------

#[derive(Debug, Serialize, Deserialize)]
struct SnippetDisk {
    id: Option<String>,
    name: String,
    keyword: Option<String>,
    template: Option<String>,
    text: Option<String>,
    #[serde(default)]
    shared: bool,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_true() -> bool {
    true
}

pub fn load_snippets(paths: &FridayPaths) -> Vec<SnippetEntry> {
    let Ok(text) = fs::read_to_string(paths.snippets_json()) else {
        return Vec::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<SnippetDisk>>(&text) else {
        return Vec::new();
    };
    items
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let template = s.template.or(s.text).unwrap_or_default();
            let arguments = parse_placeholders(&template);
            SnippetEntry {
                id: ItemId::from(s.id.unwrap_or_else(|| format!("snip:{i}")).as_str()),
                name: s.name,
                keyword: s.keyword,
                template,
                shared: s.shared,
                enabled: s.enabled,
                arguments,
            }
        })
        .collect()
}

// ---------- Usage & Learning (`usage.json`, `learning.json`) ----------

pub fn load_usage(paths: &FridayPaths) -> Vec<UsageRecord> {
    fs::read_to_string(paths.usage_json())
        .ok()
        .and_then(|txt| serde_json::from_str(&txt).ok())
        .unwrap_or_default()
}

pub fn save_usage(paths: &FridayPaths, records: &[UsageRecord]) -> std::io::Result<()> {
    let json = serde_json::to_vec(records).map_err(std::io::Error::other)?;
    write_atomic(&paths.usage_json(), &json)
}

pub fn load_learning(paths: &FridayPaths) -> Vec<LearningRecord> {
    fs::read_to_string(paths.learning_json())
        .ok()
        .and_then(|txt| serde_json::from_str(&txt).ok())
        .unwrap_or_default()
}

pub fn save_learning(paths: &FridayPaths, records: &[LearningRecord]) -> std::io::Result<()> {
    let json = serde_json::to_vec(records).map_err(std::io::Error::other)?;
    write_atomic(&paths.learning_json(), &json)
}
