//! `.fridaybackup` export and import, ported from C# `Friday.Core/Backup` (ADR-0065).
//!
//! - **Format**: C# `BackupDocument` `format: 1` (`appVersion`, `createdAt`, `counts`,
//!   `settings`, `quicklinks`, `commands`, `snippets`, `notes`, `usage`, `learning`), so files
//!   move both ways between the C# and Rust apps. Friday (Rust) adds `tiles` (C# ignores it).
//! - **Settings**: only the entries [`COVERAGE`] carries; PC-specific ones (notes folder,
//!   start-up, CLI paths, consent-like switches) never travel (`BackupSettingsCoverage`).
//! - **Import adds, never replaces** (`BackupPlanner.AddMissing`): Quicklinks, Commands,
//!   snippets, notes and tiles already on this PC stay; equal items are skipped. Usage and learning
//!   are staged and swapped in on the next start (the running engine would overwrite them).
//! - **Before importing**, the current state is written to
//!   `%LOCALAPPDATA%\Friday\backups\読み込み前-yyyyMMdd-HHmmss.fridaybackup`; the newest 5 stay.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use friday_core::models::{BackupCategory, BackupOpened, BackupPreviewSection, BackupResultLine};
use friday_search::index::UsageRecord;
use friday_search::learning::LearningRecord;
use serde_json::{Map, Value};

use crate::paths::{FridayPaths, write_atomic};
use crate::storage::LoadedSettings;

/// C# `BackupFile.CurrentFormat`.
pub const CURRENT_FORMAT: u64 = 1;
/// C# `BackupFile.Extension`.
pub const EXTENSION: &str = ".fridaybackup";
/// C# `BackupFile.MaxBytes`.
const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// C# `BackupService.PreImportKeep`.
pub const PRE_IMPORT_KEEP: usize = 5;
const PRE_IMPORT_PREFIX: &str = "読み込み前-";
/// C# `BackupText.MaxItems`.
const MAX_ITEMS: usize = 30;
/// C# `BackupPlanner.MaxNoteTitleLength` (UTF-16 units).
const MAX_NOTE_TITLE: usize = 190;
const MAX_TILE_TABS: usize = 64;
const NOT_BACKUP: &str = "Friday のバックアップのファイルではないか、壊れています。";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Carried,
    Other,
    Excluded,
}

/// C# `BackupSettingsCoverage.Entries`: every settings.json entry and whether it travels.
const COVERAGE: &[(&str, &str, Kind)] = &[
    ("ai.enabled", "AI を有効にする", Kind::Carried),
    (
        "ai.quickAskTab",
        "メインパレットの「AI に聞く [Tab]」を表示する",
        Kind::Carried,
    ),
    ("ai.defaultProvider", "既定の AI", Kind::Carried),
    ("ai.keepWarmMinutes", "Codex の待機時間", Kind::Carried),
    (
        "ai.actionsHotkey",
        "AI Actions のショートカット",
        Kind::Carried,
    ),
    (
        "ai.providers.claude.enabled",
        "Claude を有効にする",
        Kind::Carried,
    ),
    (
        "ai.providers.claude.model",
        "Claude のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.claude.hiddenModels",
        "Claude の非表示のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.claude.executable",
        "Claude のコマンドのパス",
        Kind::Excluded,
    ),
    (
        "ai.providers.codex.enabled",
        "Codex を有効にする",
        Kind::Carried,
    ),
    ("ai.providers.codex.model", "Codex のモデル", Kind::Carried),
    (
        "ai.providers.codex.hiddenModels",
        "Codex の非表示のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.codex.executable",
        "Codex のコマンドのパス",
        Kind::Excluded,
    ),
    (
        "ai.providers.ollama.enabled",
        "Ollama を有効にする",
        Kind::Carried,
    ),
    (
        "ai.providers.ollama.model",
        "Ollama のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.ollama.hiddenModels",
        "Ollama の非表示のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.ollama.endpoint",
        "Ollama の接続先",
        Kind::Carried,
    ),
    (
        "ai.providers.chatgpt.enabled",
        "ChatGPT を有効にする",
        Kind::Carried,
    ),
    (
        "ai.providers.chatgpt.model",
        "ChatGPT のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.chatgpt.hiddenModels",
        "ChatGPT の非表示のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.gemini.enabled",
        "Gemini をブラウザで使う",
        Kind::Carried,
    ),
    (
        "ai.providers.copilot.enabled",
        "Microsoft 365 Copilot を有効にする",
        Kind::Carried,
    ),
    (
        "ai.providers.copilot.model",
        "Microsoft 365 Copilot のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.copilot.hiddenModels",
        "Microsoft 365 Copilot の非表示のモデル",
        Kind::Carried,
    ),
    (
        "ai.providers.copilot.tenantId",
        "Microsoft 365 Copilot のテナント ID",
        Kind::Excluded,
    ),
    (
        "ai.providers.copilot.clientId",
        "Microsoft 365 Copilot のクライアント ID",
        Kind::Excluded,
    ),
    (
        "calculator.unitConversion",
        "単位換算を有効にする",
        Kind::Carried,
    ),
    (
        "calculator.thousandsSeparator",
        "桁区切りを表示する",
        Kind::Carried,
    ),
    (
        "windowsSettings.enabled",
        "Windows 設定を有効にする",
        Kind::Carried,
    ),
    (
        "systemActions.enabled",
        "システム操作を有効にする",
        Kind::Carried,
    ),
    (
        "systemActions.confirm",
        "システム操作の実行前に確認する",
        Kind::Carried,
    ),
    (
        "applications.hidden",
        "ランチャーに表示しないアプリ",
        Kind::Carried,
    ),
    ("applications.aliases", "アプリの別名", Kind::Carried),
    ("hotkey", "ランチャーを開くショートカット", Kind::Carried),
    (
        "fileSearchHotkey",
        "ファイル検索のショートカット",
        Kind::Carried,
    ),
    (
        "clipboardHotkey",
        "クリップボード履歴のショートカット",
        Kind::Carried,
    ),
    (
        "clipboard.enabled",
        "クリップボード履歴を有効にする",
        Kind::Carried,
    ),
    (
        "clipboard.retentionDays",
        "クリップボード履歴の保存期間",
        Kind::Carried,
    ),
    (
        "clipboard.maxItems",
        "クリップボード履歴の最大件数",
        Kind::Carried,
    ),
    (
        "clipboard.defaultAction",
        "クリップボード履歴の既定の動作",
        Kind::Carried,
    ),
    (
        "clipboard.searchTextInImages",
        "画像と PDF 内のテキストを検索する",
        Kind::Carried,
    ),
    (
        "clipboard.excludedApps",
        "クリップボード履歴から除外するアプリ",
        Kind::Carried,
    ),
    (
        "clipboard.excludedWindowTitles",
        "クリップボード履歴から除外するウィンドウ",
        Kind::Carried,
    ),
    ("snippetHotkey", "スニペットのショートカット", Kind::Carried),
    ("snippets.enabled", "スニペットを有効にする", Kind::Carried),
    (
        "snippets.showInLauncher",
        "スニペットをランチャーに表示",
        Kind::Carried,
    ),
    (
        "snippets.keywordExpansion",
        "キーワードで展開する",
        Kind::Excluded,
    ),
    (
        "tileLauncher.enabled",
        "タイルランチャーを有効にする",
        Kind::Carried,
    ),
    (
        "tileLauncher.hotkey",
        "タイルランチャーのショートカット",
        Kind::Carried,
    ),
    (
        "tileLauncher.doubleControl",
        "Ctrl のダブルタップでタイルランチャーを開く",
        Kind::Carried,
    ),
    (
        "tileLauncher.desktopDoubleClick",
        "デスクトップをダブルクリックしてタイルランチャーを開く",
        Kind::Excluded,
    ),
    (
        "tileLauncher.openAtCursor",
        "タイルランチャーをカーソルの位置に開く",
        Kind::Carried,
    ),
    (
        "tileLauncher.hideOnMouseLeave",
        "ウィンドウからカーソルが出たらタイルランチャーを非表示にする",
        Kind::Carried,
    ),
    ("notes.enabled", "Notes を有効にする", Kind::Carried),
    ("notes.folder", "ノートのフォルダ", Kind::Excluded),
    ("notes.hotkey", "ノートを開くショートカット", Kind::Carried),
    (
        "notes.createHotkey",
        "新しいノートのショートカット",
        Kind::Carried,
    ),
    (
        "notes.searchHotkey",
        "ノートを検索のショートカット",
        Kind::Carried,
    ),
    (
        "notes.tasksHotkey",
        "タスクを見るショートカット",
        Kind::Carried,
    ),
    ("notes.taskInbox", "タスクの追加先", Kind::Carried),
    (
        "notes.renderMarkdown",
        "Markdown を整形して表示する",
        Kind::Carried,
    ),
    (
        "notes.showFormattingBar",
        "ノートの書式バーを表示する",
        Kind::Carried,
    ),
    (
        "navigation.enabled",
        "ウィンドウ切り替えを有効にする",
        Kind::Carried,
    ),
    (
        "navigation.switchWindowsHotkey",
        "ウィンドウを切り替えるショートカット",
        Kind::Carried,
    ),
    (
        "navigation.switchAppWindowsHotkey",
        "同じアプリのウィンドウを切り替えるショートカット",
        Kind::Carried,
    ),
    (
        "windowManagement.enabled",
        "ウィンドウ管理を有効にする",
        Kind::Carried,
    ),
    (
        "windowManagement.showInLauncher",
        "ウィンドウ管理をランチャーに表示",
        Kind::Carried,
    ),
    ("windowManagement.gap", "ウィンドウの間隔", Kind::Carried),
    (
        "windowManagement.cycle",
        "ウィンドウ管理の繰り返し",
        Kind::Carried,
    ),
    (
        "windowManagement.hotkeys",
        "ウィンドウ管理のショートカット",
        Kind::Carried,
    ),
    ("registeredFolders", "検索するフォルダ", Kind::Carried),
    ("quicklinks", "Quicklinks", Kind::Other),
    ("commands", "Commands", Kind::Other),
    (
        "sharedDefinitionFiles",
        "共有定義の定義ファイル",
        Kind::Carried,
    ),
    (
        "loadSharedDefinitions",
        "共有定義を有効にする",
        Kind::Carried,
    ),
    ("theme", "テーマ", Kind::Carried),
    ("lightPalette", "ライトの配色", Kind::Carried),
    ("darkPalette", "ダークの配色", Kind::Carried),
    ("windowMode", "ウィンドウモード", Kind::Carried),
    ("interfaceSize", "インターフェイスの大きさ", Kind::Carried),
    ("acrylicEnabled", "背景のぼかし（Acrylic）", Kind::Carried),
    ("acrylicDensity", "背景の濃さ", Kind::Carried),
    ("startWithWindows", "サインイン時に起動する", Kind::Excluded),
    ("escapeKeyBehavior", "Esc キーの動作", Kind::Carried),
    ("popToRootSeconds", "最初の画面に戻す", Kind::Carried),
    ("paletteDraggable", "ドラッグで移動する", Kind::Carried),
    ("fallbacks.order", "検索アクションの並び順", Kind::Carried),
    (
        "fallbacks.disabled",
        "表示しない検索アクション",
        Kind::Carried,
    ),
    ("webSearch.engine", "検索エンジン", Kind::Carried),
    ("webSearch.customUrl", "検索エンジンの URL", Kind::Carried),
    ("browser", "ブラウザ", Kind::Carried),
    (
        "update.checkAutomatically",
        "更新を自動で確認する",
        Kind::Carried,
    ),
    ("update.feed", "更新の置き場", Kind::Carried),
];

fn carried() -> impl Iterator<Item = (&'static str, &'static str)> {
    COVERAGE
        .iter()
        .filter(|(_, _, kind)| *kind == Kind::Carried)
        .map(|(path, label, _)| (*path, *label))
}

/// `true` for paths the coverage table lists (tests keep it complete).
#[cfg(test)]
fn covered(path: &str) -> bool {
    COVERAGE.iter().any(|(p, _, _)| *p == path)
}

// ---------- JSON path helpers (C# `BackupSettings.Get` / `Set`) ----------

/// Value at a dotted path; `None` when a step is missing or not an object.
fn get_path<'a>(root: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.').peekable();
    let mut current = root;
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return current.get(part);
        }
        current = current.get(part)?.as_object()?;
    }
    None
}

fn set_path(root: &mut Map<String, Value>, path: &str, value: Value) {
    let mut parts: Vec<&str> = path.split('.').collect();
    let last = parts.pop().unwrap_or_default();
    let mut current = root;
    for part in parts {
        let slot = current
            .entry(part.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !slot.is_object() {
            *slot = Value::Object(Map::new());
        }
        current = slot.as_object_mut().expect("object just ensured");
    }
    current.insert(last.to_owned(), value);
}

/// Carried entries of `raw`; entries without a value are written as `null` so "back to the
/// default" travels too (C# `BackupSettings.Extract`).
fn extract_settings(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (path, _) in carried() {
        set_path(
            &mut out,
            path,
            get_path(raw, path).cloned().unwrap_or(Value::Null),
        );
    }
    out
}

/// Laid over `current`: carried entries present in `imported` replace the current value; the
/// rest stays (C# `BackupSettings.Merge`). Returns the merged raw map and the labels of entries
/// whose value changes after normalisation.
fn merge_settings(
    current: &Map<String, Value>,
    imported: &Map<String, Value>,
) -> Result<(Map<String, Value>, Vec<String>), String> {
    let mut target = current.clone();
    for (path, _) in carried() {
        if let Some(value) = get_path(imported, path) {
            set_path(&mut target, path, value.clone());
        }
    }
    crate::storage::validate_backup_settings(&target)?;
    let before = LoadedSettings::normalized_raw(current.clone());
    let after = LoadedSettings::normalized_raw(target.clone());
    let changed = carried()
        .filter(|(path, _)| get_path(&before, path) != get_path(&after, path))
        .map(|(_, label)| label.to_owned())
        .collect();
    Ok((target, changed))
}

// ---------- The file ----------

/// A note in a backup (C# `BackupNote`): title is the file name without `.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupNote {
    pub title: String,
    pub text: String,
    pub modified: Option<String>,
}

/// Read contents (C# `BackupContents`); `None` = the file has no such category.
#[derive(Clone, Debug, Default)]
pub struct BackupContents {
    pub app_version: Option<String>,
    pub created_at: Option<String>,
    pub settings: Option<Map<String, Value>>,
    pub quicklinks: Option<Vec<Value>>,
    pub commands: Option<Vec<Value>>,
    pub snippets: Option<Vec<Value>>,
    pub notes: Option<Vec<BackupNote>>,
    pub usage: Option<Vec<UsageRecord>>,
    pub learning: Option<Vec<LearningRecord>>,
    pub tiles: Option<Vec<Value>>,
}

impl BackupContents {
    pub fn has(&self, category: BackupCategory) -> bool {
        match category {
            BackupCategory::Settings => self.settings.is_some(),
            BackupCategory::Quicklinks => self.quicklinks.is_some(),
            BackupCategory::Commands => self.commands.is_some(),
            BackupCategory::Snippets => self.snippets.is_some(),
            BackupCategory::Notes => self.notes.is_some(),
            BackupCategory::Usage => self.usage.is_some() || self.learning.is_some(),
            BackupCategory::Tiles => self.tiles.is_some(),
        }
    }

    pub fn count(&self, category: BackupCategory) -> usize {
        match category {
            BackupCategory::Settings => 0,
            BackupCategory::Quicklinks => self.quicklinks.as_ref().map_or(0, Vec::len),
            BackupCategory::Commands => self.commands.as_ref().map_or(0, Vec::len),
            BackupCategory::Snippets => self.snippets.as_ref().map_or(0, Vec::len),
            BackupCategory::Notes => self.notes.as_ref().map_or(0, Vec::len),
            BackupCategory::Usage => self.usage.as_ref().map_or(0, Vec::len),
            BackupCategory::Tiles => self.tiles.as_ref().map_or(0, Vec::len),
        }
    }
}

fn non_blank(item: &Value, key: &str) -> bool {
    item.get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

fn str_of<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Reads a backup (C# `BackupFile.Read`): too big, unreadable, not a backup, newer format, or
/// settings of the wrong shape give the reason to show.
pub fn read_file(path: &Path) -> Result<BackupContents, String> {
    let file = fs::File::open(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            "ファイルが見つかりません。".to_owned()
        } else {
            format!("ファイルを読めません: {error}")
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("ファイルを読めません: {error}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(size_limit_error().to_string());
    }
    parse(std::str::from_utf8(&bytes).map_err(|_| NOT_BACKUP.to_owned())?)
}

/// C# `BackupFile.Parse`, plus Friday (Rust) `friday-backup-v1` files from earlier versions.
pub fn parse(json: &str) -> Result<BackupContents, String> {
    if json.len() as u64 > MAX_BYTES {
        return Err(size_limit_error().to_string());
    }
    let doc = serde_json::from_str::<Map<String, Value>>(json.trim_start_matches('\u{FEFF}'))
        .map_err(|_| NOT_BACKUP.to_owned())?;
    if doc.get("format").and_then(Value::as_str) == Some("friday-backup-v1") {
        return parse_legacy(&doc);
    }
    let format = doc.get("format").and_then(Value::as_u64).unwrap_or(0);
    if format < 1 {
        return Err(NOT_BACKUP.to_owned());
    }
    if format > CURRENT_FORMAT {
        return Err(
            "新しい版の Friday で作られたファイルです。Friday を更新してから読み込んでください。"
                .to_owned(),
        );
    }
    let array = |key: &str| -> Result<Option<Vec<Value>>, String> {
        match doc.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(items)) => Ok(Some(
                items.iter().filter(|v| v.is_object()).cloned().collect(),
            )),
            Some(_) => Err(NOT_BACKUP.to_owned()),
        }
    };
    let settings = match doc.get("settings") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => {
            crate::storage::validate_backup_settings(map)
                .map_err(|_| "ファイルの中の設定の形が正しくありません。".to_owned())?;
            Some(map.clone())
        }
        Some(_) => return Err(NOT_BACKUP.to_owned()),
    };
    let quicklinks = array("quicklinks")?.map(|items| {
        items
            .into_iter()
            .filter(|q| non_blank(q, "name") && non_blank(q, "path"))
            .collect()
    });
    let commands = array("commands")?.map(|items| {
        items
            .into_iter()
            .filter(|c| non_blank(c, "name") && non_blank(c, "file"))
            .collect()
    });
    let snippets = array("snippets")?.map(normalize_snippets);
    let notes = array("notes")?.map(|items| {
        items
            .iter()
            .map(|n| BackupNote {
                title: str_of(n, "title").to_owned(),
                text: str_of(n, "text").to_owned(),
                modified: n.get("modified").and_then(Value::as_str).map(str::to_owned),
            })
            .collect()
    });
    let usage = array("usage")?.map(|items| {
        items
            .into_iter()
            .filter_map(|u| serde_json::from_value::<UsageRecord>(u).ok())
            .filter(|u| !u.id.is_empty())
            .collect()
    });
    let learning = array("learning")?.map(|items| {
        items
            .into_iter()
            .filter_map(|l| serde_json::from_value::<LearningRecord>(l).ok())
            .filter(|l| !l.item_key.is_empty())
            .collect()
    });
    let tiles = match doc.get("tiles") {
        None | Some(Value::Null) => None,
        Some(Value::Array(pages)) => {
            Some(pages.iter().filter(|p| p.is_object()).cloned().collect())
        }
        Some(Value::Object(file)) => file
            .get("Pages")
            .and_then(Value::as_array)
            .map(|pages| pages.iter().filter(|p| p.is_object()).cloned().collect()),
        Some(_) => return Err(NOT_BACKUP.to_owned()),
    };
    Ok(BackupContents {
        app_version: doc
            .get("appVersion")
            .and_then(Value::as_str)
            .map(str::to_owned),
        created_at: doc
            .get("createdAt")
            .and_then(Value::as_str)
            .map(str::to_owned),
        settings,
        quicklinks,
        commands,
        snippets,
        notes,
        usage,
        learning,
        tiles,
    })
}

/// Friday (Rust) ≤ 0.2.2 `friday-backup-v1`: whole settings.json, tiles.json and snippets.json.
/// Read as the same categories; the add-only rules and the coverage table still apply.
fn parse_legacy(doc: &Map<String, Value>) -> Result<BackupContents, String> {
    let settings = doc.get("settings").and_then(Value::as_object).cloned();
    if let Some(map) = &settings {
        crate::storage::validate_backup_settings(map)
            .map_err(|_| "ファイルの中の設定の形が正しくありません。".to_owned())?;
    }
    let list = |key: &str| -> Option<Vec<Value>> {
        settings
            .as_ref()?
            .get(key)?
            .as_array()
            .map(|items| items.iter().filter(|v| v.is_object()).cloned().collect())
    };
    let snippets = doc.get("snippets").and_then(|value| match value {
        Value::Array(items) => Some(items.clone()),
        Value::Object(file) => file.get("snippets").and_then(Value::as_array).cloned(),
        _ => None,
    });
    Ok(BackupContents {
        quicklinks: list("quicklinks").map(|items| {
            items
                .into_iter()
                .filter(|q| non_blank(q, "name") && non_blank(q, "path"))
                .collect()
        }),
        commands: list("commands").map(|items| {
            items
                .into_iter()
                .filter(|c| non_blank(c, "name") && non_blank(c, "file"))
                .collect()
        }),
        settings,
        snippets: snippets.map(normalize_snippets),
        tiles: doc
            .get("tiles")
            .and_then(|t| t.get("Pages"))
            .and_then(Value::as_array)
            .map(|pages| pages.iter().filter(|p| p.is_object()).cloned().collect()),
        ..BackupContents::default()
    })
}

/// C# `SnippetStore.Normalize`: name defaults to 「無題」, text to empty, id to `name:<name>`,
/// duplicate ids get `#2`, `#3`…. Rust's `template` field reads as `text`.
fn normalize_snippets(items: Vec<Value>) -> Vec<Value> {
    let mut ids = HashSet::new();
    items
        .into_iter()
        .filter(Value::is_object)
        .map(|mut item| {
            let name = Some(str_of(&item, "name"))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or("無題")
                .to_owned();
            let text = item
                .get("text")
                .or_else(|| item.get("template"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let id = Some(str_of(&item, "id"))
                .filter(|i| !i.trim().is_empty())
                .map_or_else(|| format!("name:{name}"), str::to_owned);
            let mut unique = id.clone();
            let mut n = 2;
            while !ids.insert(unique.clone()) {
                unique = format!("{id}#{n}");
                n += 1;
            }
            let object = item.as_object_mut().expect("filtered objects");
            object.remove("template");
            object.insert("id".into(), Value::String(unique));
            object.insert("name".into(), Value::String(name));
            object.insert("text".into(), Value::String(text));
            item
        })
        .collect()
}

fn snippet_enabled(item: &Value) -> bool {
    item.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

fn trimmed_keyword(item: &Value) -> Option<String> {
    item.get("keyword")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
}

// ---------- Current state ----------

/// What the import lands on (C# `BackupCurrent`).
pub struct BackupCurrent {
    pub settings_raw: Map<String, Value>,
    pub settings_broken: bool,
    pub snippets: Vec<Value>,
    pub snippets_unreadable: bool,
    pub notes: Vec<BackupNote>,
    pub notes_dir: PathBuf,
    pub tiles: Vec<Value>,
    pub tiles_unreadable: bool,
}

fn read_json_file(path: &Path) -> Result<Option<Value>, ()> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(text.trim_start_matches('\u{FEFF}'))
            .map(Some)
            .map_err(|_| ()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Reads the current settings, snippets, notes and tiles from disk.
pub fn load_current(paths: &FridayPaths) -> BackupCurrent {
    load_current_with_notes(paths, true).0
}

fn load_current_with_notes(paths: &FridayPaths, include_notes: bool) -> (BackupCurrent, usize) {
    let loaded = LoadedSettings::load(paths);
    let notes_dir = crate::storage::notes_dir(paths, &loaded.settings.notes_folder);
    let (snippets, snippets_unreadable) = match read_json_file(&paths.snippets_json()) {
        Ok(None) => (Vec::new(), false),
        Ok(Some(Value::Array(items))) => (normalize_snippets(items), false),
        Ok(Some(Value::Object(file))) => match file.get("snippets") {
            Some(Value::Array(items)) => (normalize_snippets(items.clone()), false),
            None => (Vec::new(), false),
            Some(_) => (Vec::new(), true),
        },
        _ => (Vec::new(), true),
    };
    let (tiles, tiles_unreadable) = match read_json_file(&paths.tiles_json()) {
        Ok(None) => (Vec::new(), false),
        Ok(Some(file)) => match file.get("Pages") {
            Some(Value::Array(pages)) => (pages.clone(), false),
            None => (Vec::new(), false),
            Some(_) => (Vec::new(), true),
        },
        Err(()) => (Vec::new(), true),
    };
    let (notes, skipped) = if include_notes {
        read_notes(&notes_dir)
    } else {
        (Vec::new(), 0)
    };
    (
        BackupCurrent {
            settings_broken: loaded.parse_failed,
            settings_raw: LoadedSettings::normalized_raw(loaded.raw),
            snippets,
            snippets_unreadable,
            notes,
            notes_dir,
            tiles,
            tiles_unreadable,
        },
        skipped,
    )
}

/// Top-level `.md` notes of `dir` (C# `BackupService.ReadNotes`); unreadable ones are counted.
pub fn read_notes(dir: &Path) -> (Vec<BackupNote>, usize) {
    let Ok(docs) = crate::storage::read_notes(dir) else {
        return (Vec::new(), 0);
    };
    let mut skipped = 0;
    let notes = docs
        .into_iter()
        .filter_map(|doc| {
            if doc.read_error.is_some() {
                skipped += 1;
                return None;
            }
            let modified = doc.stamp.map(|stamp| {
                chrono::DateTime::<chrono::Utc>::from(stamp.modified)
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                    .replace('Z', "+00:00")
            });
            Some(BackupNote {
                title: doc.title,
                text: doc.body,
                modified,
            })
        })
        .collect();
    (notes, skipped)
}

// ---------- Export ----------

/// C# `BackupService.SuggestedFileName`.
pub fn suggested_file_name(now: chrono::DateTime<chrono::Local>) -> String {
    format!("Friday-バックアップ-{}{EXTENSION}", now.format("%Y%m%d"))
}

/// C# `BackupService.PreImportFileName`: name order is time order.
pub fn pre_import_file_name(now: chrono::DateTime<chrono::Local>) -> String {
    format!(
        "{PRE_IMPORT_PREFIX}{}{EXTENSION}",
        now.format("%Y%m%d-%H%M%S")
    )
}

/// C# `BackupService.ExpiredPreImports`: Friday's own pre-import files past the newest `keep`.
pub fn expired_pre_imports(names: &[String], keep: usize) -> Vec<String> {
    let mut ours: Vec<&String> = names
        .iter()
        .filter(|name| is_pre_import_name(name))
        .collect();
    ours.sort_by_key(|name| std::cmp::Reverse(name.to_lowercase()));
    ours.into_iter().skip(keep).cloned().collect()
}

/// `^読み込み前-\d{8}-\d{6}\.fridaybackup$` (case-insensitive extension).
fn is_pre_import_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(PRE_IMPORT_PREFIX) else {
        return false;
    };
    let ext_at = rest.len().saturating_sub(EXTENSION.len());
    if rest.len() != 15 + EXTENSION.len() || !rest.is_char_boundary(ext_at) {
        return false;
    }
    let (stamp, ext) = rest.split_at(ext_at);
    let b = stamp.as_bytes();
    ext.eq_ignore_ascii_case(EXTENSION)
        && b.len() == 15
        && b[8] == b'-'
        && b[..8].iter().chain(&b[9..]).all(u8::is_ascii_digit)
}

/// The document for `selected` (C# `BackupService.Compose`).
fn compose(
    selected: &[BackupCategory],
    current: &BackupCurrent,
    usage: &[UsageRecord],
    learning: &[LearningRecord],
    now: chrono::DateTime<chrono::Local>,
) -> Map<String, Value> {
    let mut doc = Map::new();
    doc.insert("format".into(), Value::from(CURRENT_FORMAT));
    doc.insert(
        "appVersion".into(),
        Value::String(env!("CARGO_PKG_VERSION").to_owned()),
    );
    doc.insert(
        "createdAt".into(),
        Value::String(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)),
    );
    let mut counts = Map::new();
    let list = |key: &str| -> Vec<Value> {
        current
            .settings_raw
            .get(key)
            .and_then(Value::as_array)
            .map(|items| items.iter().filter(|v| v.is_object()).cloned().collect())
            .unwrap_or_default()
    };
    let mut body = Map::new();
    for category in BackupCategory::ALL {
        if !selected.contains(&category) {
            continue;
        }
        let count = match category {
            BackupCategory::Settings => {
                body.insert(
                    "settings".into(),
                    Value::Object(extract_settings(&current.settings_raw)),
                );
                1
            }
            BackupCategory::Quicklinks => {
                let items = list("quicklinks");
                let n = items.len();
                body.insert("quicklinks".into(), Value::Array(items));
                n
            }
            BackupCategory::Commands => {
                let items = list("commands");
                let n = items.len();
                body.insert("commands".into(), Value::Array(items));
                n
            }
            BackupCategory::Snippets => {
                body.insert("snippets".into(), Value::Array(current.snippets.clone()));
                current.snippets.len()
            }
            BackupCategory::Notes => {
                let notes = current
                    .notes
                    .iter()
                    .map(|note| {
                        let mut row = Map::new();
                        row.insert("title".into(), Value::String(note.title.clone()));
                        row.insert("text".into(), Value::String(note.text.clone()));
                        if let Some(modified) = &note.modified {
                            row.insert("modified".into(), Value::String(modified.clone()));
                        }
                        Value::Object(row)
                    })
                    .collect();
                body.insert("notes".into(), Value::Array(notes));
                current.notes.len()
            }
            BackupCategory::Usage => {
                body.insert(
                    "usage".into(),
                    serde_json::to_value(usage).unwrap_or(Value::Array(Vec::new())),
                );
                body.insert(
                    "learning".into(),
                    serde_json::to_value(learning).unwrap_or(Value::Array(Vec::new())),
                );
                usage.len()
            }
            BackupCategory::Tiles => {
                body.insert("tiles".into(), Value::Array(current.tiles.clone()));
                current.tiles.len()
            }
        };
        counts.insert(category.key().into(), Value::from(count));
    }
    doc.insert("counts".into(), Value::Object(counts));
    doc.extend(body);
    doc
}

fn size_limit_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "ファイルが大きすぎます（{} MB まで）。",
            MAX_BYTES / 1024 / 1024
        ),
    )
}

#[derive(Default)]
struct BackupBuffer(Vec<u8>);

impl Write for BackupBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.0.len() as u64).saturating_add(bytes.len() as u64) > MAX_BYTES {
            return Err(size_limit_error());
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn serialize_document(doc: &Map<String, Value>) -> io::Result<Vec<u8>> {
    let mut bytes = BackupBuffer::default();
    serde_json::to_writer_pretty(&mut bytes, doc).map_err(io::Error::from)?;
    Ok(bytes.0)
}

fn write_document(path: &Path, doc: &Map<String, Value>) -> io::Result<()> {
    write_atomic(path, &serialize_document(doc)?)
}

/// Writes `selected` to `path` (C# `BackupService.Export`). A broken settings file or unreadable
/// snippets are never written out as defaults or empty. Returns the result sentence.
pub fn export(
    paths: &FridayPaths,
    path: &Path,
    selected: &[BackupCategory],
    usage: &[UsageRecord],
    learning: &[LearningRecord],
) -> Result<String, String> {
    let (current, skipped_notes) =
        load_current_with_notes(paths, selected.contains(&BackupCategory::Notes));
    let touches_settings = selected.iter().any(|c| {
        matches!(
            c,
            BackupCategory::Settings | BackupCategory::Quicklinks | BackupCategory::Commands
        )
    });
    if touches_settings && current.settings_broken {
        return Err(
            "設定ファイルが壊れているため、書き出しませんでした。設定ファイルを直してください。"
                .into(),
        );
    }
    if selected.contains(&BackupCategory::Snippets) && current.snippets_unreadable {
        return Err("スニペットのファイルを読めないため、書き出しませんでした。".into());
    }
    if selected.contains(&BackupCategory::Tiles) && current.tiles_unreadable {
        return Err("タイルのファイルを読めないため、書き出しませんでした。".into());
    }
    let doc = compose(selected, &current, usage, learning, chrono::Local::now());
    write_document(path, &doc).map_err(|error| format!("書き出せませんでした: {error}"))?;
    let counts = doc.get("counts").and_then(Value::as_object);
    let parts: Vec<String> = BackupCategory::ALL
        .into_iter()
        .filter(|c| selected.contains(c))
        .map(|c| {
            if c.has_count() {
                let n = counts
                    .and_then(|m| m.get(c.key()))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                format!("{} {n} 件", c.label())
            } else {
                c.label().to_owned()
            }
        })
        .collect();
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let text = format!("{name} に書き出しました（{}）。", parts.join("、"));
    Ok(if skipped_notes > 0 {
        format!("{text}読めなかったノート {skipped_notes} 件は入れていません。")
    } else {
        text
    })
}

// ---------- Plan ----------

/// Items to add and the number skipped as already present (C# `ListImportPlan<T>`).
#[derive(Clone, Debug)]
pub struct ListPlan<T> {
    pub added: Vec<T>,
    pub skipped: usize,
}

impl<T> Default for ListPlan<T> {
    fn default() -> Self {
        Self {
            added: Vec::new(),
            skipped: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SnippetAddition {
    pub snippet: Value,
    pub dropped_keyword: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NoteAddition {
    pub note: BackupNote,
    pub title: String,
}

/// C# `ImportPlan`.
#[derive(Clone, Debug, Default)]
pub struct ImportPlan {
    pub selected: Vec<BackupCategory>,
    pub blocked: BTreeMap<BackupCategory, String>,
    pub merged_settings: Option<Map<String, Value>>,
    pub changed_settings: Vec<String>,
    pub quicklinks: Option<ListPlan<Value>>,
    pub commands: Option<ListPlan<Value>>,
    pub snippets: Option<ListPlan<SnippetAddition>>,
    pub snippets_after: Option<Vec<Value>>,
    pub notes: Option<ListPlan<NoteAddition>>,
    pub tiles: Option<ListPlan<Value>>,
    pub usage_count: usize,
    pub learning_count: usize,
}

impl ImportPlan {
    /// Whether settings.json changes (C# `WritesSettings`).
    pub fn writes_settings(&self) -> bool {
        self.merged_settings.is_some()
            && (!self.changed_settings.is_empty()
                || self
                    .quicklinks
                    .as_ref()
                    .is_some_and(|p| !p.added.is_empty())
                || self.commands.as_ref().is_some_and(|p| !p.added.is_empty()))
    }
}

fn add_missing<K: Eq + std::hash::Hash>(
    existing: &[Value],
    incoming: &[Value],
    key: impl Fn(&Value) -> K,
) -> ListPlan<Value> {
    let mut seen: HashSet<K> = existing.iter().map(&key).collect();
    let mut plan = ListPlan::default();
    for item in incoming {
        if seen.insert(key(item)) {
            plan.added.push(item.clone());
        } else {
            plan.skipped += 1;
        }
    }
    plan
}

fn trimmed(item: &Value, key: &str) -> String {
    str_of(item, key).trim().to_owned()
}

/// C# `BackupPlanner.Plan`.
pub fn plan(
    file: &BackupContents,
    selected: &[BackupCategory],
    current: &BackupCurrent,
) -> ImportPlan {
    let chosen: Vec<BackupCategory> = BackupCategory::ALL
        .into_iter()
        .filter(|c| selected.contains(c) && file.has(*c))
        .collect();
    let has = |c: BackupCategory| chosen.contains(&c);
    let mut plan = ImportPlan {
        selected: chosen.clone(),
        ..ImportPlan::default()
    };
    let touches_settings = has(BackupCategory::Settings)
        || has(BackupCategory::Quicklinks)
        || has(BackupCategory::Commands);
    if touches_settings && current.settings_broken {
        // Keep a half-fixed settings file (same rule as saving from the settings screen).
        for c in [
            BackupCategory::Settings,
            BackupCategory::Quicklinks,
            BackupCategory::Commands,
        ] {
            if has(c) {
                plan.blocked.insert(
                    c,
                    "設定ファイルが壊れているため読み込みません。設定ファイルを直してから読み込んでください。".into(),
                );
            }
        }
    } else if touches_settings {
        let mut merged = current.settings_raw.clone();
        if has(BackupCategory::Settings)
            && let Some(imported) = &file.settings
        {
            match merge_settings(&current.settings_raw, imported) {
                Ok((settings, changed)) => {
                    merged = settings;
                    plan.changed_settings = changed;
                }
                Err(_) => {
                    plan.blocked.insert(
                        BackupCategory::Settings,
                        "ファイルの中の設定の形が正しくありません。".into(),
                    );
                }
            }
        }
        let existing = |key: &str| -> Vec<Value> {
            current
                .settings_raw
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        if has(BackupCategory::Quicklinks) {
            let old = existing("quicklinks");
            let p = add_missing(&old, file.quicklinks.as_deref().unwrap_or_default(), |q| {
                (trimmed(q, "name"), trimmed(q, "path"))
            });
            merged.insert(
                "quicklinks".into(),
                Value::Array(old.into_iter().chain(p.added.iter().cloned()).collect()),
            );
            plan.quicklinks = Some(p);
        }
        if has(BackupCategory::Commands) {
            let old = existing("commands");
            let p = add_missing(&old, file.commands.as_deref().unwrap_or_default(), |c| {
                (
                    trimmed(c, "name"),
                    trimmed(c, "file"),
                    trimmed(c, "args"),
                    trimmed(c, "workingDirectory"),
                )
            });
            merged.insert(
                "commands".into(),
                Value::Array(old.into_iter().chain(p.added.iter().cloned()).collect()),
            );
            plan.commands = Some(p);
        }
        plan.merged_settings = Some(merged);
    }
    if has(BackupCategory::Snippets) {
        if current.snippets_unreadable {
            plan.blocked.insert(
                BackupCategory::Snippets,
                "今のスニペットのファイルを読めないため読み込みません。".into(),
            );
        } else {
            let (p, after) = plan_snippets(
                &current.snippets,
                file.snippets.as_deref().unwrap_or_default(),
            );
            plan.snippets = Some(p);
            plan.snippets_after = Some(after);
        }
    }
    if has(BackupCategory::Notes) {
        plan.notes = Some(plan_notes(
            &current.notes,
            file.notes.as_deref().unwrap_or_default(),
        ));
    }
    if has(BackupCategory::Tiles) {
        if current.tiles_unreadable {
            plan.blocked.insert(
                BackupCategory::Tiles,
                "今のタイルのファイルを読めないため読み込みません。".into(),
            );
        } else {
            plan.tiles = Some(plan_tiles(
                &current.tiles,
                file.tiles.as_deref().unwrap_or_default(),
            ));
        }
    }
    if has(BackupCategory::Usage) {
        plan.usage_count = file.usage.as_ref().map_or(0, Vec::len);
        plan.learning_count = file.learning.as_ref().map_or(0, Vec::len);
    }
    plan
}

/// C# `BackupPlanner.PlanSnippets`: same name and text are skipped; a taken id gets a new one;
/// a keyword already used by an enabled snippet is dropped from the added one.
fn plan_snippets(
    existing: &[Value],
    incoming: &[Value],
) -> (ListPlan<SnippetAddition>, Vec<Value>) {
    let mut contents: HashSet<(String, String)> = existing
        .iter()
        .map(|s| (str_of(s, "name").to_owned(), str_of(s, "text").to_owned()))
        .collect();
    let mut ids: HashSet<String> = existing
        .iter()
        .map(|s| str_of(s, "id").to_owned())
        .collect();
    let mut keywords: HashSet<String> = existing
        .iter()
        .filter(|s| snippet_enabled(s))
        .filter_map(trimmed_keyword)
        .map(|k| k.to_lowercase())
        .collect();
    let mut plan = ListPlan::default();
    for snippet in incoming {
        if !contents.insert((
            str_of(snippet, "name").to_owned(),
            str_of(snippet, "text").to_owned(),
        )) {
            plan.skipped += 1;
            continue;
        }
        let mut next = snippet.clone();
        if !ids.insert(str_of(&next, "id").to_owned()) {
            let id = new_id();
            ids.insert(id.clone());
            next["id"] = Value::String(id);
        }
        let mut dropped = None;
        if let Some(keyword) = trimmed_keyword(&next)
            && snippet_enabled(&next)
            && !keywords.insert(keyword.to_lowercase())
        {
            dropped = Some(keyword);
            next["keyword"] = Value::Null;
        }
        plan.added.push(SnippetAddition {
            snippet: next,
            dropped_keyword: dropped,
        });
    }
    let after = existing
        .iter()
        .cloned()
        .chain(plan.added.iter().map(|a| a.snippet.clone()))
        .collect();
    (plan, after)
}

/// A random 32-hex id (C# `Guid.NewGuid().ToString("N")`).
fn new_id() -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = Sha256::new();
    hasher.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes(),
    );
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hasher.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// C# `BackupPlanner.PlanNotes`: same title (or「title n」) and same body are skipped; a title
/// already used gets「title 2」, 「title 3」….
fn plan_notes(existing: &[BackupNote], incoming: &[BackupNote]) -> ListPlan<NoteAddition> {
    let mut titles: HashSet<String> = existing.iter().map(|n| n.title.to_lowercase()).collect();
    let mut bodies: HashMap<String, Vec<String>> = HashMap::new();
    for note in existing {
        bodies
            .entry(normalize_newlines(&note.text))
            .or_default()
            .push(note.title.clone());
    }
    let mut plan = ListPlan::default();
    for note in incoming {
        let title = safe_note_title(&note.title);
        let body = normalize_newlines(&note.text);
        if bodies
            .get(&body)
            .is_some_and(|same| same.iter().any(|t| is_same_or_numbered(t, &title)))
        {
            plan.skipped += 1;
            continue;
        }
        let mut claimed = title.clone();
        let mut n = 2;
        while !titles.insert(claimed.to_lowercase()) {
            claimed = format!("{title} {n}");
            n += 1;
        }
        bodies.entry(body).or_default().push(claimed.clone());
        plan.added.push(NoteAddition {
            note: note.clone(),
            title: claimed,
        });
    }
    plan
}

/// `candidate` is `title` or 「title <digits>」, ignoring case (C# `IsSameOrNumbered`).
fn is_same_or_numbered(candidate: &str, title: &str) -> bool {
    if candidate.to_lowercase() == title.to_lowercase() {
        return true;
    }
    let prefix = format!("{title} ").to_lowercase();
    let lower = candidate.to_lowercase();
    lower.len() > prefix.len()
        && lower.starts_with(&prefix)
        && lower[prefix.len()..].bytes().all(|b| b.is_ascii_digit())
}

/// Tabs whose name is not on this PC yet are added (Friday extension; the 64-tab limit holds).
fn plan_tiles(existing: &[Value], incoming: &[Value]) -> ListPlan<Value> {
    let mut names: HashSet<String> = existing
        .iter()
        .map(|p| str_of(p, "Name").trim().to_lowercase())
        .collect();
    let mut plan = ListPlan::default();
    for page in incoming {
        if existing.len() + plan.added.len() >= MAX_TILE_TABS
            || !names.insert(str_of(page, "Name").trim().to_lowercase())
        {
            plan.skipped += 1;
        } else {
            plan.added.push(page.clone());
        }
    }
    plan
}

/// C# `BackupPlanner.SafeNoteTitle`: characters a file name cannot hold become `_`, outer `.`
/// and a trailing `.md` go, reserved names get `_`, empty becomes「無題」, long titles are cut
/// so a number still fits under 200.
pub fn safe_note_title(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if c <= '\u{1f}' || r#""<>|:*?\/"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut title = replaced.trim().to_owned();
    if title.len() >= 3 && title[title.len() - 3..].eq_ignore_ascii_case(".md") {
        title.truncate(title.len() - 3);
    }
    let mut title = title.trim().trim_matches('.').trim().to_owned();
    if title.encode_utf16().count() > MAX_NOTE_TITLE {
        let mut units = 0;
        let mut end = 0;
        for (index, ch) in title.char_indices() {
            if units + ch.len_utf16() > MAX_NOTE_TITLE {
                break;
            }
            units += ch.len_utf16();
            end = index + ch.len_utf8();
        }
        title = title[..end].trim_end().trim_end_matches('.').to_owned();
    }
    if title.is_empty() {
        return "無題".to_owned();
    }
    match friday_core::notes::validate_title(&title) {
        Ok(valid) => valid.to_owned(),
        Err(_) => friday_core::notes::validate_title(&format!("{title}_"))
            .map_or_else(|_| format!("{title}_"), str::to_owned),
    }
}

// ---------- Preview text (C# `BackupText`) ----------

fn limit(items: Vec<String>) -> Vec<String> {
    if items.len() <= MAX_ITEMS {
        return items;
    }
    let rest = items.len() - MAX_ITEMS;
    items
        .into_iter()
        .take(MAX_ITEMS)
        .chain(std::iter::once(format!("ほか {rest} 件")))
        .collect()
}

fn heading(label: &str, added: usize, skipped: usize) -> String {
    match (added, skipped) {
        (0, 0) => format!("{label}: 足すものはありません"),
        (0, _) => format!("{label}: 同じものがすでにあるため、足しません（{skipped} 件）"),
        (_, 0) => format!("{label}: {added} 件を足します"),
        _ => format!("{label}: {added} 件を足します（同じものがある {skipped} 件は足しません）"),
    }
}

/// C# `BackupText.Done`.
pub fn done(label: &str, added: usize, skipped: usize) -> String {
    match (added, skipped) {
        (0, 0) => format!("{label}: 足すものはありませんでした。"),
        (0, _) => format!("{label}: 同じものがすでにあるため、足しませんでした（{skipped} 件）。"),
        (_, 0) => format!("{label}: {added} 件を足しました。"),
        _ => format!(
            "{label}: {added} 件を足しました（同じものがある {skipped} 件は足していません）。"
        ),
    }
}

/// C# `BackupText.Describe`: what each selected category will do.
pub fn describe(plan: &ImportPlan) -> Vec<BackupPreviewSection> {
    let mut sections = Vec::new();
    for category in &plan.selected {
        let label = category.label();
        if let Some(reason) = plan.blocked.get(category) {
            sections.push(BackupPreviewSection {
                title: format!("{label}: 読み込みません"),
                items: vec![reason.clone()],
            });
            continue;
        }
        let section = match category {
            BackupCategory::Settings => {
                if plan.changed_settings.is_empty() {
                    BackupPreviewSection {
                        title: "設定: 変わる項目はありません".into(),
                        items: Vec::new(),
                    }
                } else {
                    BackupPreviewSection {
                        title: format!(
                            "設定: 次の {} 項目が置き換わります",
                            plan.changed_settings.len()
                        ),
                        items: limit(plan.changed_settings.clone()),
                    }
                }
            }
            BackupCategory::Quicklinks => {
                let Some(p) = &plan.quicklinks else { continue };
                BackupPreviewSection {
                    title: heading(label, p.added.len(), p.skipped),
                    items: limit(
                        p.added
                            .iter()
                            .map(|q| format!("{} — {}", str_of(q, "name"), str_of(q, "path")))
                            .collect(),
                    ),
                }
            }
            BackupCategory::Commands => {
                let Some(p) = &plan.commands else { continue };
                // They run programs: show what runs before importing.
                BackupPreviewSection {
                    title: heading(label, p.added.len(), p.skipped),
                    items: limit(
                        p.added
                            .iter()
                            .map(|c| {
                                let args = str_of(c, "args");
                                if args.trim().is_empty() {
                                    format!("{} — {}", str_of(c, "name"), str_of(c, "file"))
                                } else {
                                    format!("{} — {} {args}", str_of(c, "name"), str_of(c, "file"))
                                }
                            })
                            .collect(),
                    ),
                }
            }
            BackupCategory::Snippets => {
                let Some(p) = &plan.snippets else { continue };
                BackupPreviewSection {
                    title: heading(label, p.added.len(), p.skipped),
                    items: limit(
                        p.added
                            .iter()
                            .map(|a| match &a.dropped_keyword {
                                Some(keyword) => format!(
                                    "{}（キーワード「{keyword}」は今のスニペットと重なるため外します）",
                                    str_of(&a.snippet, "name")
                                ),
                                None => str_of(&a.snippet, "name").to_owned(),
                            })
                            .collect(),
                    ),
                }
            }
            BackupCategory::Notes => {
                let Some(p) = &plan.notes else { continue };
                BackupPreviewSection {
                    title: heading(label, p.added.len(), p.skipped),
                    items: limit(
                        p.added
                            .iter()
                            .map(|n| {
                                if n.title == n.note.title {
                                    n.title.clone()
                                } else {
                                    format!("{}（元の題名「{}」）", n.title, n.note.title)
                                }
                            })
                            .collect(),
                    ),
                }
            }
            BackupCategory::Usage => BackupPreviewSection {
                title: "使用実績・学習: 置き換わります".into(),
                items: vec![
                    "今の使用実績・学習・お気に入りが、ファイルの内容に置き換わります。Friday を再起動したときに反映されます。".into(),
                ],
            },
            BackupCategory::Tiles => {
                let Some(p) = &plan.tiles else { continue };
                BackupPreviewSection {
                    title: heading(label, p.added.len(), p.skipped),
                    items: limit(p.added.iter().map(|t| str_of(t, "Name").to_owned()).collect()),
                }
            }
        };
        sections.push(section);
    }
    sections
}

/// C# `BackupText.SettingsResult`.
fn settings_result(plan: &ImportPlan) -> Vec<String> {
    let mut lines = Vec::new();
    if plan.merged_settings.is_none() {
        return lines;
    }
    if plan.selected.contains(&BackupCategory::Settings)
        && !plan.blocked.contains_key(&BackupCategory::Settings)
    {
        lines.push(if plan.changed_settings.is_empty() {
            "設定: 変わる項目はありませんでした。".to_owned()
        } else {
            format!(
                "設定: {} 項目を置き換えました。",
                plan.changed_settings.len()
            )
        });
    }
    if let Some(p) = &plan.quicklinks {
        lines.push(done("Quicklinks", p.added.len(), p.skipped));
    }
    if let Some(p) = &plan.commands {
        lines.push(done("Commands", p.added.len(), p.skipped));
    }
    lines
}

// ---------- Import ----------

/// What an import changed, for the backend to reload (C# `BackupImportResult`).
#[derive(Debug, Default)]
pub struct ImportOutcome {
    pub lines: Vec<BackupResultLine>,
    pub settings_written: bool,
    pub snippets_changed: bool,
    pub notes_changed: bool,
    pub tiles_changed: bool,
    pub usage_staged: bool,
}

fn line(text: impl Into<String>, failed: bool) -> BackupResultLine {
    BackupResultLine {
        text: text.into(),
        failed,
    }
}

/// C# `BackupService.Import`: the current state is written to `backups` first (nothing happens
/// when that fails), then each category applies on its own; one failing does not stop the rest.
pub fn import(
    paths: &FridayPaths,
    file: &BackupContents,
    selected: &[BackupCategory],
    usage: &[UsageRecord],
    learning: &[LearningRecord],
) -> Result<ImportOutcome, String> {
    let current = load_current(paths);
    write_pre_import(paths, &current, usage, learning).map_err(|error| {
        format!("読み込む前の状態を残せないため、読み込みませんでした: {error}")
    })?;
    let plan = plan(file, selected, &current);
    let mut out = ImportOutcome::default();
    for (category, reason) in &plan.blocked {
        out.lines
            .push(line(format!("{}: {reason}", category.label()), true));
    }
    if plan.writes_settings() {
        let merged = plan.merged_settings.clone().unwrap_or_default();
        match serde_json::to_vec_pretty(&Value::Object(merged))
            .map_err(std::io::Error::other)
            .and_then(|bytes| write_atomic(&paths.settings_json(), &bytes))
        {
            Ok(()) => out.settings_written = true,
            Err(error) => out.lines.push(line(
                format!("設定・Quicklinks・Commands: 書き込めませんでした: {error}"),
                true,
            )),
        }
    }
    if out.settings_written || !plan.writes_settings() {
        out.lines
            .extend(settings_result(&plan).into_iter().map(|t| line(t, false)));
    }
    if let Some(p) = &plan.snippets {
        if p.added.is_empty() {
            out.lines
                .push(line(done("スニペット", 0, p.skipped), false));
        } else {
            match write_snippets(paths, plan.snippets_after.as_deref().unwrap_or_default()) {
                Ok(()) => {
                    out.snippets_changed = true;
                    out.lines
                        .push(line(done("スニペット", p.added.len(), p.skipped), false));
                }
                Err(error) => out.lines.push(line(
                    format!("スニペット: 書き込めませんでした（{error}）"),
                    true,
                )),
            }
        }
    }
    if let Some(p) = &plan.notes {
        let mut written = 0;
        let mut failures = Vec::new();
        for addition in &p.added {
            match write_note(&current.notes_dir, addition) {
                Ok(()) => written += 1,
                Err(error) => failures.push(format!("「{}」: {error}", addition.title)),
            }
        }
        out.notes_changed = written > 0;
        out.lines
            .push(line(done("ノート", written, p.skipped), false));
        out.lines.extend(
            failures
                .into_iter()
                .map(|f| line(format!("ノート: 書けませんでした {f}"), true)),
        );
    }
    if let Some(p) = &plan.tiles {
        if p.added.is_empty() {
            out.lines.push(line(done("タイル", 0, p.skipped), false));
        } else {
            match write_tiles(paths, &current.tiles, &p.added) {
                Ok(()) => {
                    out.tiles_changed = true;
                    out.lines
                        .push(line(done("タイル", p.added.len(), p.skipped), false));
                }
                Err(error) => out
                    .lines
                    .push(line(format!("タイル: 書き込めませんでした: {error}"), true)),
            }
        }
    }
    if plan.selected.contains(&BackupCategory::Usage) {
        match stage_usage(paths, file.usage.as_deref(), file.learning.as_deref()) {
            Ok(()) => {
                out.usage_staged = true;
                out.lines.push(line(
                    "使用実績・学習: Friday を再起動すると、読み込んだものに置き換わります。",
                    false,
                ));
            }
            Err(error) => out.lines.push(line(
                format!("使用実績・学習: 書き込めませんでした: {error}"),
                true,
            )),
        }
    }
    Ok(out)
}

fn write_snippets(paths: &FridayPaths, after: &[Value]) -> Result<(), String> {
    let path = paths.snippets_json();
    let doc = match read_json_file(&path) {
        Ok(Some(Value::Object(mut file))) => {
            file.insert("snippets".into(), Value::Array(after.to_vec()));
            Value::Object(file)
        }
        Ok(Some(Value::Array(_)) | None) => serde_json::json!({ "snippets": after }),
        _ => return Err("今のスニペットのファイルを読めません".into()),
    };
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
    write_atomic(&path, &bytes).map_err(|e| e.to_string())
}

fn write_tiles(paths: &FridayPaths, existing: &[Value], added: &[Value]) -> Result<(), String> {
    let path = paths.tiles_json();
    let mut doc = match read_json_file(&path) {
        Ok(Some(Value::Object(file))) => file,
        Ok(None) => Map::new(),
        _ => return Err("今のタイルのファイルを読めません".into()),
    };
    doc.insert(
        "Pages".into(),
        Value::Array(existing.iter().chain(added).cloned().collect()),
    );
    let bytes = serde_json::to_vec_pretty(&Value::Object(doc)).map_err(|e| e.to_string())?;
    write_atomic(&path, &bytes).map_err(|e| e.to_string())
}

/// Writes one imported note under its claimed title (the next free number if taken meanwhile),
/// keeping its modified time (C# `NotesRepository.Import`).
fn write_note(dir: &Path, addition: &NoteAddition) -> Result<(), String> {
    let path = crate::storage::claim_note(dir, &addition.title, None, |path| {
        crate::storage::write_new_note(path, &addition.note.text)
    })
    .map_err(|error| error.to_string())?;
    if let Some(modified) = addition
        .note
        .modified
        .as_deref()
        .and_then(|m| chrono::DateTime::parse_from_rfc3339(m).ok())
        && let Ok(file) = fs::OpenOptions::new().write(true).open(&path)
    {
        let time: std::time::SystemTime = modified.with_timezone(&chrono::Utc).into();
        let _ = file.set_modified(time);
    }
    Ok(())
}

/// C# `BackupUsagePending.UsagePath` / `LearningPath`.
pub fn usage_pending_path(paths: &FridayPaths) -> PathBuf {
    paths.local.join("usage.pending.json")
}

pub fn learning_pending_path(paths: &FridayPaths) -> PathBuf {
    paths.local.join("learning.pending.json")
}

/// C# `BackupUsagePending.Stage`: the running engine keeps its own copy and saves it on exit,
/// so the imported lists wait beside the files and replace them on the next start.
fn stage_usage(
    paths: &FridayPaths,
    usage: Option<&[UsageRecord]>,
    learning: Option<&[LearningRecord]>,
) -> std::io::Result<()> {
    if let Some(usage) = usage {
        let bytes = serde_json::to_vec(usage).map_err(std::io::Error::other)?;
        write_atomic(&usage_pending_path(paths), &bytes)?;
    }
    if let Some(learning) = learning {
        let bytes = serde_json::to_vec(learning).map_err(std::io::Error::other)?;
        write_atomic(&learning_pending_path(paths), &bytes)?;
    }
    Ok(())
}

/// C# `BackupUsagePending.ApplyIfStaged`: called at start before usage is read. A file that
/// cannot be moved stays for the next start.
pub fn apply_staged_usage(paths: &FridayPaths) -> bool {
    let mut applied = false;
    for (pending, target) in [
        (usage_pending_path(paths), paths.usage_json()),
        (learning_pending_path(paths), paths.learning_json()),
    ] {
        if !pending.exists() {
            continue;
        }
        match fs::rename(&pending, &target) {
            Ok(()) => applied = true,
            Err(error) => crate::log_warn!(
                "Friday: 読み込んだ使用実績を反映できません（次の起動でまた試します）: {error}"
            ),
        }
    }
    applied
}

/// Writes every readable category to `backups` and prunes old files (C# `WritePreImport`).
fn write_pre_import(
    paths: &FridayPaths,
    current: &BackupCurrent,
    usage: &[UsageRecord],
    learning: &[LearningRecord],
) -> std::io::Result<PathBuf> {
    let mut all: Vec<BackupCategory> = BackupCategory::ALL.to_vec();
    if current.settings_broken {
        all.retain(|c| {
            !matches!(
                c,
                BackupCategory::Settings | BackupCategory::Quicklinks | BackupCategory::Commands
            )
        });
    }
    if current.snippets_unreadable {
        all.retain(|c| *c != BackupCategory::Snippets);
    }
    if current.tiles_unreadable {
        all.retain(|c| *c != BackupCategory::Tiles);
    }
    let now = chrono::Local::now();
    let dir = paths.local.join("backups");
    let path = dir.join(pre_import_file_name(now));
    // Check the bytes before they are published: a backup that does not read back must never
    // appear under its final name (it would count as the safety copy and push out a good one).
    let bytes = serialize_document(&compose(&all, current, usage, learning, now))?;
    verify_pre_import_bytes(&bytes)?;
    write_atomic(&path, &bytes)?;
    let names: Vec<String> = fs::read_dir(&dir)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for expired in expired_pre_imports(&names, PRE_IMPORT_KEEP) {
        if let Err(error) = fs::remove_file(dir.join(&expired)) {
            crate::log_warn!(
                "Friday: 古い読み込み前のバックアップを消せません: {expired}: {error}"
            );
        }
    }
    Ok(path)
}

/// Reads the staged pre-import backup back the way [`read_file`] would, before it is published.
fn verify_pre_import_bytes(bytes: &[u8]) -> io::Result<()> {
    let invalid = |error: String| io::Error::new(io::ErrorKind::InvalidData, error);
    let text = std::str::from_utf8(bytes).map_err(|_| invalid(NOT_BACKUP.to_owned()))?;
    parse(text).map(drop).map_err(invalid)
}

/// Summary of an opened file for the settings screen.
pub fn opened(path: &Path, file: &BackupContents) -> BackupOpened {
    BackupOpened {
        path: path.to_string_lossy().into_owned(),
        file_name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        created_at: file.created_at.clone(),
        app_version: file.app_version.clone(),
        categories: BackupCategory::ALL
            .into_iter()
            .filter(|c| file.has(*c))
            .map(|c| (c, file.count(c)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "friday-backup-{name}-{}-{}",
            std::process::id(),
            new_id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn pre_import_bytes_are_checked_before_they_are_published() {
        assert!(verify_pre_import_bytes(b"not a backup").is_err());
        assert!(verify_pre_import_bytes(&[0xFF, 0xFE, 0x00]).is_err());
        assert!(verify_pre_import_bytes(br#"{"format":1}"#).is_ok());
    }

    #[test]
    fn export_import_and_pre_import_backup_enforce_the_same_limit() {
        let root = temp_root("backup-size-limit");
        let paths = FridayPaths::from_root(&root);
        let notes = paths.default_notes_dir();
        fs::create_dir_all(&notes).unwrap();
        let big_note = notes.join("large.md");
        let data = vec![b'a'; MAX_BYTES as usize + 1];
        fs::write(&big_note, &data).unwrap();
        let oversized = root.join("oversized.fridaybackup");
        fs::write(&oversized, data).unwrap();
        let destination = root.join("export.fridaybackup");
        fs::write(&destination, "previous export").unwrap();
        let limit = size_limit_error().to_string();

        assert!(read_file(&oversized).unwrap_err().contains(&limit));
        let error = export(&paths, &destination, &[BackupCategory::Notes], &[], &[]).unwrap_err();
        assert!(error.contains(&limit), "{error}");
        assert_eq!(fs::read_to_string(destination).unwrap(), "previous export");

        let incoming =
            parse(r#"{"format":1,"notes":[{"title":"new","text":"new body"}]}"#).unwrap();
        let error = import(&paths, &incoming, &[BackupCategory::Notes], &[], &[])
            .err()
            .unwrap();
        assert!(error.contains(&limit), "{error}");
        assert!(!notes.join("new.md").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn coverage_lists_carried_and_excluded_entries() {
        assert!(covered("notes.folder"));
        assert!(!carried().any(|(p, _)| p == "notes.folder" || p == "startWithWindows"));
        assert!(carried().any(|(p, _)| p == "theme"));
    }

    #[test]
    fn pre_import_names_rotate_newest_five() {
        let names: Vec<String> = (1..=7)
            .map(|d| format!("読み込み前-2026120{d}-101010.fridaybackup"))
            .chain([
                "other.fridaybackup".to_owned(),
                "読み込み前-x.fridaybackup".to_owned(),
            ])
            .collect();
        let expired = expired_pre_imports(&names, 5);
        assert_eq!(
            expired,
            vec![
                "読み込み前-20261202-101010.fridaybackup".to_owned(),
                "読み込み前-20261201-101010.fridaybackup".to_owned()
            ]
        );
    }

    #[test]
    fn safe_note_titles_match_csharp_rules() {
        assert_eq!(safe_note_title("ns:key.path"), "ns_key.path");
        assert_eq!(safe_note_title("  .hidden.md "), "hidden");
        assert_eq!(safe_note_title("CON"), "CON_");
        assert_eq!(safe_note_title("..."), "無題");
        assert_eq!(safe_note_title("ünïcödé"), "ünïcödé");
    }

    #[test]
    fn import_adds_missing_items_and_keeps_this_pcs_own() {
        let root = temp_root("add-only");
        let paths = FridayPaths::from_root(&root);
        let notes = root.join("notes");
        let folder = notes.to_string_lossy().replace('\\', "\\\\");
        write_atomic(
            &paths.settings_json(),
            format!(
                r#"{{"theme":"Dark","startWithWindows":false,"notes":{{"enabled":true,"folder":"{folder}"}},
                "quicklinks":[{{"id":"a","name":"Mine","path":"https://mine"}}],
                "commands":[{{"id":"c","name":"Local","file":"local.exe"}}]}}"#
            )
            .as_bytes(),
        )
        .unwrap();
        write_atomic(
            &paths.snippets_json(),
            br#"{"snippets":[{"id":"s1","name":"Sig","text":"Regards","keyword":";sig","enabled":true}]}"#,
        )
        .unwrap();
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("Memo.md"), "same body").unwrap();

        let file = parse(
            r#"{"format":1,"settings":{"theme":"Light","startWithWindows":true,"notes":{"folder":"D:\\elsewhere"}},
            "quicklinks":[{"name":"Mine","path":"https://mine"},{"name":"Theirs","path":"https://theirs"}],
            "commands":[{"name":"Remote","file":"remote.exe","args":"-x"}],
            "snippets":[{"id":"s1","name":"Other","text":"x","keyword":";SIG"},{"id":"s9","name":"Sig","text":"Regards"}],
            "notes":[{"title":"Memo","text":"same body"},{"title":"Memo","text":"new body"}],
            "usage":[{"id":"app:x","uses":3,"last_used_unix":null,"pinned":true}],"learning":[]}"#,
        )
        .unwrap();
        let all = BackupCategory::ALL.to_vec();
        let current = load_current(&paths);
        let p = plan(&file, &all, &current);
        assert_eq!(p.changed_settings, vec!["テーマ".to_owned()]);
        let preview = describe(&p);
        assert!(preview.iter().any(|s| s.title == "Quicklinks: 1 件を足します（同じものがある 1 件は足しません）"));

        let out = import(&paths, &file, &all, &[], &[]).unwrap();
        assert!(out.lines.iter().all(|l| !l.failed), "{:?}", out.lines);
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(paths.settings_json()).unwrap()).unwrap();
        assert_eq!(settings["theme"], "Light");
        assert_eq!(settings["startWithWindows"], false, "PC-specific stays");
        assert_eq!(
            settings["notes"]["folder"],
            Value::String(notes.to_string_lossy().into_owned())
        );
        let links = settings["quicklinks"].as_array().unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0]["id"], "a", "this PC's Quicklink kept first");
        assert_eq!(settings["commands"].as_array().unwrap().len(), 2);

        let snippets: Value =
            serde_json::from_str(&fs::read_to_string(paths.snippets_json()).unwrap()).unwrap();
        let snippets = snippets["snippets"].as_array().unwrap();
        assert_eq!(snippets.len(), 2, "same name+text skipped, other added");
        assert_ne!(snippets[1]["id"], "s1", "taken id replaced");
        assert_eq!(snippets[1]["keyword"], Value::Null, "keyword clash dropped");

        assert!(notes.join("Memo 2.md").is_file());
        assert_eq!(
            fs::read_to_string(notes.join("Memo 2.md")).unwrap(),
            "new body"
        );
        assert!(usage_pending_path(&paths).is_file());
        assert!(apply_staged_usage(&paths));
        assert!(paths.usage_json().is_file());
        let backups: Vec<_> = fs::read_dir(paths.local.join("backups")).unwrap().collect();
        assert_eq!(backups.len(), 1, "pre-import backup written");

        // Importing the same file again adds nothing.
        let again = import(&paths, &file, &all, &[], &[]).unwrap();
        assert!(
            again
                .lines
                .iter()
                .any(|l| l.text.starts_with("Quicklinks: 同じものがすでにある")),
            "{:?}",
            again.lines
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_writes_csharp_format_without_pc_specific_settings() {
        let root = temp_root("export");
        let paths = FridayPaths::from_root(&root);
        write_atomic(
            &paths.settings_json(),
            br#"{"theme":"Light","startWithWindows":true,"notes":{"folder":"D:\\n"},"quicklinks":[{"name":"A","path":"B"}]}"#,
        )
        .unwrap();
        let out = root.join("b.fridaybackup");
        let msg = export(
            &paths,
            &out,
            &[BackupCategory::Settings, BackupCategory::Quicklinks],
            &[],
            &[],
        )
        .unwrap();
        assert!(msg.contains("Quicklinks 1 件"), "{msg}");
        let doc: Value = serde_json::from_str(&fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(doc["format"], 1);
        assert_eq!(doc["settings"]["theme"], "Light");
        assert!(doc["settings"].get("startWithWindows").is_none());
        assert!(doc["settings"]["notes"].get("folder").is_none());
        assert!(
            doc.get("notes").is_none(),
            "unselected categories are absent"
        );
        assert!(
            parse(&fs::read_to_string(&out).unwrap())
                .unwrap()
                .has(BackupCategory::Quicklinks)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
