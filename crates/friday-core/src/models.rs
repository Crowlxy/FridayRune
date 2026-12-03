//! Shared domain models across Launcher, File Search, Clipboard, Snippets, Tasks,
//! Notes, Tiles, Switcher, AI, Settings, Actions, and Dialogs.

use serde::{Deserialize, Serialize};

/// Stable identifier for any searchable/actionable item.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemId(pub String);

impl From<&str> for ItemId {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

/// Top-level screens pushed inside the main palette (`PaletteNavigation`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PaletteMode {
    #[default]
    Launcher,
    FileSearch,
    Clipboard,
    Snippets,
    Tasks,
    Ai,
}

impl PaletteMode {
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Launcher => "Search anything...",
            Self::FileSearch => "ファイルやフォルダを検索…",
            Self::Clipboard => "クリップボードの履歴を検索…",
            Self::Snippets => "スニペットを検索…",
            Self::Tasks => "タスクを検索…",
            Self::Ai => "追いの質問を入力…",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Launcher => "ランチャー",
            Self::FileSearch => "ファイル検索",
            Self::Clipboard => "クリップボード履歴",
            Self::Snippets => "スニペット",
            Self::Tasks => "タスク",
            Self::Ai => "AI に聞く",
        }
    }
}

/// Which top-level Friday window/view is currently active in Phase 2 preview or multi-window host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FridayWindowKind {
    #[default]
    Palette,
    Settings,
    Notes,
    TileLauncher,
    WindowSwitcher,
}

/// Semantic tile tone (maps 1:1 to Friday's `SettingsTone` / `Tile{Color}Brush`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TileTone {
    Slate,
    Ink,
    Blue,
    Teal,
    Green,
    Amber,
    Orange,
    Red,
    Purple,
}

/// Item category shown in Launcher and File Search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    Application,
    File,
    Folder,
    Quicklink,
    Command,
    WindowsSetting,
    SystemAction,
    BuiltinFeature,
    WindowCommand,
    WebFallback,
    FileSearchFallback,
    AiFallback,
}

impl ItemKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Application => "アプリケーション",
            Self::File => "ファイル",
            Self::Folder => "フォルダ",
            Self::Quicklink => "Quicklink",
            Self::Command => "Command",
            Self::WindowsSetting => "Windows 設定",
            Self::SystemAction => "システム操作",
            Self::BuiltinFeature => "機能",
            Self::WindowCommand => "Command",
            Self::WebFallback => "Web 検索",
            Self::FileSearchFallback => "ファイル検索",
            Self::AiFallback => "AI",
        }
    }

    pub fn default_tone(self) -> TileTone {
        match self {
            Self::Application | Self::WindowCommand | Self::WebFallback => TileTone::Blue,
            Self::File => TileTone::Slate,
            Self::Folder => TileTone::Amber,
            Self::Quicklink | Self::FileSearchFallback => TileTone::Teal,
            Self::Command => TileTone::Ink,
            Self::WindowsSetting => TileTone::Slate,
            Self::SystemAction => TileTone::Red,
            Self::BuiltinFeature => TileTone::Teal,
            Self::AiFallback => TileTone::Purple,
        }
    }
}

/// Decoded straight-alpha sRGB RGBA8 icon bitmap (`rgba.len() == width * height * 4`).
///
/// The monotonic `id` lets UI layers cache a single GPU texture / `rune::Pixels` handle per unique
/// icon (for example, all `.rs` rows share one cached `IconBitmap` and upload once to the atlas).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconBitmap {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: std::sync::Arc<[u8]>,
}

/// Visual icon hint for an item row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconHint {
    Glyph {
        codepoint: char,
        tone: Option<TileTone>,
    },
    Folder,
    FileExt(String),
    AppBadge {
        monogram: String,
        tone: TileTone,
    },
    Browser,
    ColorSwatch(u32),
    ImageThumb,
    WindowLayout(String),
}

/// Character highlight range (byte indices in UTF-8 title) for matched query characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchRange {
    pub start: usize,
    pub end: usize,
}

/// Quicklink / Snippet inline argument specification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentSpec {
    pub name: String,
    pub placeholder: String,
    pub required: bool,
    pub choices: Vec<String>,
    #[serde(default)]
    pub initial_value: String,
}

/// A single result entry in Launcher or File Search.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchItem {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,
    /// Optional parent path shown after title in Launcher (shortened with `~`).
    pub location: Option<String>,
    /// Full path or URI for preview/actions.
    pub target_path: String,
    pub section: String,
    pub icon: IconHint,
    pub pinned: bool,
    pub primary_action_label: String,
    pub match_ranges: Vec<MatchRange>,
    pub arguments: Vec<ArgumentSpec>,
    /// Optional target mode when activating a built-in feature row.
    pub opens_mode: Option<PaletteMode>,
    /// Optional target window when activating a built-in feature row.
    pub opens_window: Option<FridayWindowKind>,
}

/// File search type filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileTypeFilter {
    #[default]
    All,
    Document,
    Image,
    Audio,
    Video,
    Folder,
    Archive,
}

impl FileTypeFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Folder,
        Self::Document,
        Self::Image,
        Self::Audio,
        Self::Video,
        Self::Archive,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "すべての種類",
            Self::Document => "書類",
            Self::Image => "画像",
            Self::Audio => "音声",
            Self::Video => "動画",
            Self::Folder => "フォルダ",
            Self::Archive => "圧縮ファイル",
        }
    }
}

/// Clipboard item type filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipboardTypeFilter {
    #[default]
    All,
    Text,
    Link,
    Image,
    Color,
    File,
    /// An e-mail address or `mailto:` (C# `TextForm.Email`).
    Email,
}

impl ClipboardTypeFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Text,
        Self::Link,
        Self::Image,
        Self::Color,
        Self::File,
        Self::Email,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "すべての種類",
            Self::Text => "テキスト",
            Self::Link => "リンク",
            Self::Image => "画像",
            Self::Color => "色",
            Self::File => "ファイル",
            Self::Email => "メールアドレス",
        }
    }
}

/// Clipboard history entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: ItemId,
    pub kind: ClipboardTypeFilter,
    pub title: String,
    pub full_text: String,
    pub source_app: String,
    pub timestamp_label: String,
    #[serde(default)]
    pub created_unix: Option<i64>,
    pub date_group: String,
    pub size_label: String,
    pub dimensions: Option<String>,
    pub color_rgba: Option<[u8; 4]>,
    pub pinned: bool,
    pub file_missing: bool,
}

/// Snippet entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetEntry {
    pub id: ItemId,
    pub name: String,
    pub keyword: Option<String>,
    pub template: String,
    pub shared: bool,
    pub enabled: bool,
    #[serde(default, rename = "showConfirmation")]
    pub show_confirmation: bool,
    pub arguments: Vec<ArgumentSpec>,
}

/// Note task item (shown in Palette Tasks mode).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEntry {
    pub id: ItemId,
    pub text: String,
    pub completed: bool,
    pub due_label: Option<String>,
    pub note_id: String,
    pub note_title: String,
}

/// Note document (shown in floating Notes window).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteDocument {
    pub id: String,
    pub title: String,
    pub body: String,
    pub updated_label: String,
    #[serde(skip)]
    pub read_error: Option<String>,
    #[serde(skip)]
    pub stamp: Option<crate::notes::NoteStamp>,
}

impl NoteDocument {
    /// Display title matching `NoteTitle.DisplayTitle`: unnamed notes (`"無題"`, `"無題 2"`, ...)
    /// derive their visible label from the first non-empty Markdown line without renaming the file.
    pub fn display_title(&self) -> String {
        crate::note_title::note_display_title(&self.title, &self.body)
    }
}

/// Configured Quicklink entry editable in Settings › Quicklinks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuicklinkEntry {
    pub id: String,
    pub name: String,
    pub link: String,
    #[serde(default = "default_true_model")]
    pub enabled: bool,
}

/// Configured Custom Command entry editable in Settings › Commands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomCommandEntry {
    pub id: String,
    pub name: String,
    pub file: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub working_directory: String,
    #[serde(default = "default_true_model")]
    pub enabled: bool,
}

fn default_true_model() -> bool {
    true
}

/// Preview metadata key-value row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InfoRow {
    pub label: String,
    pub value: String,
}

/// Folder preview child entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderChildPreview {
    pub name: String,
    pub is_dir: bool,
    pub ext: String,
}

/// Preview content for right-hand pane in File Search / Clipboard / Snippets.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewContent {
    None,
    Loading,
    Text {
        content: String,
        matches: Vec<MatchRange>,
        active_match: usize,
        /// More matches exist than `matches` holds (C# `_previewMatchesTruncated`, shown as
        /// 「一致 n / m+」).
        matches_truncated: bool,
    },
    Folder {
        items: Vec<FolderChildPreview>,
        remaining_count: usize,
    },
    /// Decoded real image preview (files and clipboard images) rendered via `rune::Pixels`.
    Image {
        bitmap: IconBitmap,
        caption: String,
        width: u32,
        height: u32,
    },
    ImageMock {
        caption: String,
        width: u32,
        height: u32,
        accent_bars: Vec<f32>,
    },
    Color {
        rgba: [u8; 4],
        hex: String,
        rgb: String,
        hsl: String,
    },
    MissingFile {
        message: String,
    },
}

/// Full preview payload.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewData {
    pub title: String,
    pub content: PreviewContent,
    pub info: Vec<InfoRow>,
}

/// Action entry inside Ctrl+K Popover Menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEntry {
    pub id: String,
    pub label: String,
    pub glyph: char,
    pub shortcut: Vec<String>,
    pub destructive: bool,
    pub requires_confirm: bool,
    pub separator_before: bool,
}

/// AI conversation turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTurn {
    pub question: String,
    pub answer_markdown: String,
    pub provider: String,
    pub status: AiTurnStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiTurnStatus {
    Sending,
    Streaming,
    Done,
    Stopped,
    Error,
}

/// Tile Launcher slot and tab models.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileSlot {
    pub name: String,
    pub path: String,
    pub icon: IconHint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TileSize {
    Small,
    #[default]
    Standard,
    Large,
}

impl TileSize {
    pub fn cell_dims(self) -> (f32, f32) {
        match self {
            Self::Small => (64.0, 60.0),
            Self::Standard => (80.0, 72.0),
            Self::Large => (96.0, 88.0),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "小",
            Self::Standard => "標準",
            Self::Large => "大",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileTab {
    pub id: String,
    pub name: String,
    pub columns: usize,
    pub rows: usize,
    pub size: TileSize,
    pub slots: Vec<Option<TileSlot>>,
}

/// Window entry for Alt+Tab Window Switcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitcherWindowItem {
    pub id: String,
    pub title: String,
    pub app_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    pub tone: TileTone,
    pub aspect_ratio: u16, // ratio * 100
    pub badge_key: String,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default)]
    pub monitor: isize,
    #[serde(default)]
    pub native_size: Option<(i32, i32)>,
}

impl SwitcherWindowItem {
    pub fn aspect(&self) -> f64 {
        self.native_size
            .filter(|&(_, height)| height > 0)
            .map_or(f64::from(self.aspect_ratio) / 100.0, |(width, height)| {
                f64::from(width) / f64::from(height)
            })
    }
}

/// Status of a search response (for loading/skeleton/error/empty UI verification).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchStatus {
    Ready,
    LoadingContent,
    EmptyNoResults,
    EmptyGettingStarted,
    ShareDisconnected,
}

/// Result page from `SearchService`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchPage {
    pub generation: u64,
    pub status: SearchStatus,
    pub items: Vec<SearchItem>,
    pub fallbacks: Vec<SearchItem>,
    pub total_count: usize,
    pub status_notice: Option<String>,
}

/// Confirmation dialog payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmDialog {
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: String,
    pub destructive: bool,
    /// When `false`, pressing Enter selects Cancel instead of confirming (ADR-0071:
    /// destructive system power/session actions default to Cancel; Clipboard clear-all defaults to Confirm).
    #[serde(default)]
    pub default_confirm: bool,
    pub pending_action_id: String,
    pub pending_target_id: ItemId,
}

/// Transient HUD toast inside the palette.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudNotice {
    pub message: String,
    pub is_error: bool,
}

/// Configured search folder shown in Settings › ファイル検索.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredFolderItem {
    pub path: String,
    pub max_depth: usize,
}

/// Live search index summary exposed to Settings › ファイル検索.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStatus {
    pub item_count: usize,
    pub scanning: bool,
    pub registered_folders: Vec<RegisteredFolderItem>,
}

/// Software update state exposed to Settings › 情報 (ADR-0031 port, GitHub Releases feed).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatus {
    /// Running version (`CARGO_PKG_VERSION`), e.g. `0.2.0`.
    pub current_version: String,
    /// One-line Japanese status shown in Settings (C# `UpdateService.Status`).
    pub status_text: String,
    /// A check / download is in progress.
    pub busy: bool,
    /// Updating is possible in this build (installed/portable exe with a reachable feed).
    pub enabled: bool,
    /// Version staged and ready; restarting switches to it.
    pub ready_version: Option<String>,
    /// Release page URL of the newest known release (for "変更点を見る").
    pub release_url: Option<String>,
    /// Release notes (Markdown body) of the newest known release.
    pub release_notes: Option<String>,
}

/// Live AI provider configuration and local availability exposed to Settings › AI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiProviderSummary {
    pub id: String,
    pub name: String,
    pub monogram: String,
    pub tone: TileTone,
    pub subtitle: String,
    pub status: String,
    pub available: bool,
    pub enabled: bool,
    pub is_default: bool,
}

/// One 「既定のモデル」 choice (C# `AiModelChoice`). An empty `provider` is 自動; an empty
/// `model` is that provider's own default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiModelChoice {
    pub provider: String,
    pub model: String,
    pub title: String,
    /// The current 「既定のモデル」.
    pub selected: bool,
}

/// Settings › AI detail of one provider: its editable location and its listed models.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiProviderDetail {
    pub id: String,
    /// 「実行ファイル」 or 「接続先」; `None` when nothing can be set.
    pub location_label: Option<String>,
    pub location: String,
    /// `(model, visible)` for each model the provider lists.
    pub models: Vec<(String, bool)>,
}

/// Backup category (C# `BackupCategory`, ADR-0065 §1), in on-screen order. `Tiles` is a Friday
/// (Rust) addition: C# backups have no tiles and ignore the extra `tiles` key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BackupCategory {
    Settings,
    Quicklinks,
    Commands,
    Snippets,
    Notes,
    Usage,
    Tiles,
}

impl BackupCategory {
    pub const ALL: [Self; 7] = [
        Self::Settings,
        Self::Quicklinks,
        Self::Commands,
        Self::Snippets,
        Self::Notes,
        Self::Usage,
        Self::Tiles,
    ];

    /// On-screen name (C# `BackupCategories.Label`).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Settings => "設定",
            Self::Quicklinks => "Quicklinks",
            Self::Commands => "Commands",
            Self::Snippets => "スニペット",
            Self::Notes => "ノート",
            Self::Usage => "使用実績・学習",
            Self::Tiles => "タイル",
        }
    }

    /// Name in the file's `counts` (C# `BackupCategories.Key`).
    pub const fn key(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Quicklinks => "quicklinks",
            Self::Commands => "commands",
            Self::Snippets => "snippets",
            Self::Notes => "notes",
            Self::Usage => "usage",
            Self::Tiles => "tiles",
        }
    }

    /// Selected for export at first: notes and usage are personal (C# `IncludedByDefault`).
    pub const fn included_by_default(self) -> bool {
        !matches!(self, Self::Notes | Self::Usage)
    }

    /// Whether the category shows a count (C# `HasCount`).
    pub const fn has_count(self) -> bool {
        !matches!(self, Self::Settings)
    }
}

/// A backup file opened for import: what it holds (categories with counts) and when it was made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupOpened {
    pub path: String,
    pub file_name: String,
    pub created_at: Option<String>,
    pub app_version: Option<String>,
    pub categories: Vec<(BackupCategory, usize)>,
}

/// One category's preview before importing (C# `BackupPreviewSection`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupPreviewSection {
    pub title: String,
    pub items: Vec<String>,
}

/// One result line after importing (C# `BackupResultLine`); `failed` shows in the warning colour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupResultLine {
    pub text: String,
    pub failed: bool,
}
