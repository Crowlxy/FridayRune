//! Explicit, deterministic Phase 2 mock backend implementing `SearchService`,
//! `PreviewService`, `ActionService`, and `WorkspaceService`.
//!
//! Uses realistic Japanese business demo data inspired by Friday's own guide dataset
//! (見積 / 売上 / 営業定例 / 社内ポータル / スニペット / タイル / ノート / AI).
//! Clearly labeled as mock backend; zero access to real user files or `%APPDATA%\Friday`.

use crate::models::{
    ActionEntry, AiTurn, AiTurnStatus, ArgumentSpec, ClipboardEntry, ClipboardTypeFilter,
    FileTypeFilter, FolderChildPreview, FridayWindowKind, IconHint, InfoRow, ItemId, ItemKind,
    MatchRange, NoteDocument, PaletteMode, PreviewContent, PreviewData, SearchItem, SearchPage,
    SearchStatus, SnippetEntry, SwitcherWindowItem, TaskEntry, TileSize, TileSlot, TileTab,
    TileTone,
};
use crate::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use crate::settings::FridaySettings;

/// Complete in-memory mock backend for Phase 2 UI verification and GATE 1 evaluation.
pub struct MockBackend {
    pub settings: FridaySettings,
    pub launcher_items: Vec<SearchItem>,
    pub file_items: Vec<SearchItem>,
    pub clipboard: Vec<ClipboardEntry>,
    pub snippets: Vec<SnippetEntry>,
    pub tasks: Vec<TaskEntry>,
    pub notes: Vec<NoteDocument>,
    pub tile_tabs: Vec<TileTab>,
    pub switcher_windows: Vec<SwitcherWindowItem>,
    pub ai_turns: Vec<AiTurn>,
    pub simulate_content_loading: bool,
    pub simulate_share_disconnected: bool,
    /// Behave as if `tiles.json` could not be read (the Tile Launcher turns read-only).
    pub simulate_tiles_read_only: bool,
    /// Fail every `tiles.json` save with this reason (the board reverts to the last saved one).
    pub simulate_tiles_save_error: Option<String>,
    /// The tabs as last saved, restored when a simulated save fails.
    pub tiles_saved: Option<Vec<TileTab>>,
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBackend {
    pub fn new() -> Self {
        let launcher_items = vec![
            SearchItem {
                id: "feat:files".into(),
                kind: ItemKind::BuiltinFeature,
                title: "ファイルを検索".to_owned(),
                location: None,
                target_path: "friday://files".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F3AF}',
                    tone: Some(TileTone::Teal),
                },
                pinned: true,
                primary_action_label: "ファイル検索を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::FileSearch),
                opens_window: None,
            },
            SearchItem {
                id: "feat:clipboard".into(),
                kind: ItemKind::BuiltinFeature,
                title: "クリップボード履歴".to_owned(),
                location: None,
                target_path: "friday://clipboard".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F2CA}',
                    tone: Some(TileTone::Orange),
                },
                pinned: true,
                primary_action_label: "クリップボード履歴を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Clipboard),
                opens_window: None,
            },
            SearchItem {
                id: "feat:snippets".into(),
                kind: ItemKind::BuiltinFeature,
                title: "スニペット".to_owned(),
                location: None,
                target_path: "friday://snippets".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F2F0}',
                    tone: Some(TileTone::Green),
                },
                pinned: false,
                primary_action_label: "スニペットを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Snippets),
                opens_window: None,
            },
            SearchItem {
                id: "feat:notes".into(),
                kind: ItemKind::BuiltinFeature,
                title: "Notes を開く".to_owned(),
                location: None,
                target_path: "friday://notes".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F56C}',
                    tone: Some(TileTone::Amber),
                },
                pinned: false,
                primary_action_label: "Notes を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: Some(FridayWindowKind::Notes),
            },
            SearchItem {
                id: "feat:tiles".into(),
                kind: ItemKind::BuiltinFeature,
                title: "タイルランチャー".to_owned(),
                location: None,
                target_path: "friday://tiles".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F134}',
                    tone: Some(TileTone::Blue),
                },
                pinned: false,
                primary_action_label: "タイルランチャーを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: Some(FridayWindowKind::TileLauncher),
            },
            SearchItem {
                id: "feat:tasks".into(),
                kind: ItemKind::BuiltinFeature,
                title: "ノートのタスク".to_owned(),
                location: None,
                target_path: "friday://tasks".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{EC92}',
                    tone: Some(TileTone::Amber),
                },
                pinned: false,
                primary_action_label: "タスクを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Tasks),
                opens_window: None,
            },
            SearchItem {
                id: "feat:switcher".into(),
                kind: ItemKind::BuiltinFeature,
                title: "ウィンドウ切り替え".to_owned(),
                location: None,
                target_path: "friday://switcher".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F18E}',
                    tone: Some(TileTone::Teal),
                },
                pinned: false,
                primary_action_label: "切り替え窓を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: Some(FridayWindowKind::WindowSwitcher),
            },
            SearchItem {
                id: "feat:ai".into(),
                kind: ItemKind::BuiltinFeature,
                title: "AI に聞く (Ollama / Claude)".to_owned(),
                location: None,
                target_path: "friday://ai".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{EB34}',
                    tone: Some(TileTone::Purple),
                },
                pinned: false,
                primary_action_label: "AI を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Ai),
                opens_window: None,
            },
            SearchItem {
                id: "dir:mitsumori".into(),
                kind: ItemKind::Folder,
                title: "見積".to_owned(),
                location: Some("W:\\営業部".to_owned()),
                target_path: "W:\\営業部\\見積".to_owned(),
                section: "検索結果".to_owned(),
                icon: IconHint::Folder,
                pinned: false,
                primary_action_label: "フォルダを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "file:mitsumori_memo".into(),
                kind: ItemKind::File,
                title: "見積依頼メモ.md".to_owned(),
                location: Some("W:\\営業部\\見積".to_owned()),
                target_path: "W:\\営業部\\見積\\見積依頼メモ.md".to_owned(),
                section: "検索結果".to_owned(),
                icon: IconHint::FileExt("md".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "file:mitsumori_tpl".into(),
                kind: ItemKind::File,
                title: "見積書テンプレート.xlsx".to_owned(),
                location: Some("W:\\営業部\\見積".to_owned()),
                target_path: "W:\\営業部\\見積\\見積書テンプレート.xlsx".to_owned(),
                section: "検索結果".to_owned(),
                icon: IconHint::FileExt("xlsx".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "file:mitsumori_a".into(),
                kind: ItemKind::File,
                title: "見積書_A社_2026-10.xlsx".to_owned(),
                location: Some("W:\\営業部\\見積".to_owned()),
                target_path: "W:\\営業部\\見積\\見積書_A社_2026-10.xlsx".to_owned(),
                section: "検索結果".to_owned(),
                icon: IconHint::FileExt("xlsx".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "file:uriage_png".into(),
                kind: ItemKind::File,
                title: "売上推移_2026年度.png".to_owned(),
                location: Some("W:\\営業部\\売上".to_owned()),
                target_path: "W:\\営業部\\売上\\売上推移_2026年度.png".to_owned(),
                section: "検索結果".to_owned(),
                icon: IconHint::FileExt("png".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "ql:portal".into(),
                kind: ItemKind::Quicklink,
                title: "社内ポータルで検索".to_owned(),
                location: None,
                target_path: "https://portal.example.com/search?q={query}".to_owned(),
                section: "検索結果".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F4E5}',
                    tone: Some(TileTone::Slate),
                },
                pinned: false,
                primary_action_label: "Quicklink を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: vec![ArgumentSpec {
                    name: "引数".to_owned(),
                    placeholder: "検索語".to_owned(),
                    required: true,
                    choices: Vec::new(),
                    initial_value: String::new(),
                }],
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "app:vscode".into(),
                kind: ItemKind::Application,
                title: "Visual Studio Code".to_owned(),
                location: None,
                target_path:
                    "C:\\Users\\demo\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe"
                        .to_owned(),
                section: "アプリ".to_owned(),
                icon: IconHint::AppBadge {
                    monogram: "VS".to_owned(),
                    tone: TileTone::Blue,
                },
                pinned: false,
                primary_action_label: "アプリを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "app:terminal".into(),
                kind: ItemKind::Application,
                title: "Windows Terminal".to_owned(),
                location: None,
                target_path: "wt.exe".to_owned(),
                section: "アプリ".to_owned(),
                icon: IconHint::AppBadge {
                    monogram: ">_".to_owned(),
                    tone: TileTone::Ink,
                },
                pinned: false,
                primary_action_label: "アプリを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "cmd:build".into(),
                kind: ItemKind::Command,
                title: "Cargo Release Build".to_owned(),
                location: None,
                target_path: "cargo build --release".to_owned(),
                section: "Commands".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{EE6F}',
                    tone: Some(TileTone::Ink),
                },
                pinned: false,
                primary_action_label: "Command を実行".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "winset:display".into(),
                kind: ItemKind::WindowsSetting,
                title: "ディスプレイ設定".to_owned(),
                location: None,
                target_path: "ms-settings:display".to_owned(),
                section: "Windows 設定".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F6AA}',
                    tone: Some(TileTone::Slate),
                },
                pinned: false,
                primary_action_label: "設定を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "winmgmt:left".into(),
                kind: ItemKind::WindowCommand,
                title: "左半分に配置".to_owned(),
                location: None,
                target_path: "winmgmt:left-half".to_owned(),
                section: "ウィンドウ管理".to_owned(),
                icon: IconHint::WindowLayout("left-half".to_owned()),
                pinned: false,
                primary_action_label: "ウィンドウを配置".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "sys:lock".into(),
                kind: ItemKind::SystemAction,
                title: "PC をロック".to_owned(),
                location: None,
                target_path: "system:lock".to_owned(),
                section: "システム操作".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{E619}',
                    tone: Some(TileTone::Red),
                },
                pinned: false,
                primary_action_label: "実行".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "sys:restart".into(),
                kind: ItemKind::SystemAction,
                title: "PC を再起動".to_owned(),
                location: None,
                target_path: "system:restart".to_owned(),
                section: "システム操作".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{E619}',
                    tone: Some(TileTone::Red),
                },
                pinned: false,
                primary_action_label: "再起動…".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
        ];

        let file_items = vec![
            SearchItem {
                id: "f:report_sep".into(),
                kind: ItemKind::File,
                title: "月次売上レポート_2026年9月.xlsx".to_owned(),
                location: Some("W:\\営業部\\売上".to_owned()),
                target_path: "W:\\営業部\\売上\\月次売上レポート_2026年9月.xlsx".to_owned(),
                section: "売上".to_owned(),
                icon: IconHint::FileExt("xlsx".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "f:uriage_memo".into(),
                kind: ItemKind::File,
                title: "売上メモ.md".to_owned(),
                location: Some("W:\\営業部\\売上".to_owned()),
                target_path: "W:\\営業部\\売上\\売上メモ.md".to_owned(),
                section: "売上".to_owned(),
                icon: IconHint::FileExt("md".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "f:uriage_oct".into(),
                kind: ItemKind::File,
                title: "売上集計_2026年10月.xlsx".to_owned(),
                location: Some("W:\\営業部\\売上".to_owned()),
                target_path: "W:\\営業部\\売上\\売上集計_2026年10月.xlsx".to_owned(),
                section: "売上".to_owned(),
                icon: IconHint::FileExt("xlsx".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "f:uriage_png".into(),
                kind: ItemKind::File,
                title: "売上推移_2026年度.png".to_owned(),
                location: Some("W:\\営業部\\売上".to_owned()),
                target_path: "W:\\営業部\\売上\\売上推移_2026年度.png".to_owned(),
                section: "売上".to_owned(),
                icon: IconHint::FileExt("png".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "f:uriage_budget".into(),
                kind: ItemKind::File,
                title: "売上予実管理表_2026年度.xlsx".to_owned(),
                location: Some("W:\\営業部\\売上".to_owned()),
                target_path: "W:\\営業部\\売上\\売上予実管理表_2026年度.xlsx".to_owned(),
                section: "売上".to_owned(),
                icon: IconHint::FileExt("xlsx".to_owned()),
                pinned: false,
                primary_action_label: "ファイルを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "f:dir_mitsumori".into(),
                kind: ItemKind::Folder,
                title: "見積".to_owned(),
                location: Some("W:\\営業部".to_owned()),
                target_path: "W:\\営業部\\見積".to_owned(),
                section: "営業部".to_owned(),
                icon: IconHint::Folder,
                pinned: false,
                primary_action_label: "フォルダを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
        ];

        let clipboard = vec![
            ClipboardEntry {
                id: "clip:1".into(),
                kind: ClipboardTypeFilter::Text,
                title: "10/6 営業定例の議事メモ: A 社の見積は 10/9 までに提出…".to_owned(),
                full_text: "10/6 営業定例の議事メモ:\n- A 社の見積は 10/9 までに提出する\n- 経費精算の締めは 10/31\n- 新サービスの提案書は v3 で確定し、来週の定例で共有する。".to_owned(),
                source_app: "Notes".to_owned(),
                timestamp_label: "今日 12:52".to_owned(),
                created_unix: None,
                date_group: "ピン留め".to_owned(),
                size_label: "148 B".to_owned(),
                dimensions: None,
                color_rgba: None,
                pinned: true,
                file_missing: false,
            },
            ClipboardEntry {
                id: "clip:2".into(),
                kind: ClipboardTypeFilter::Text,
                title: "〒100-0001 東京都千代田区千代田 1-1".to_owned(),
                full_text: "〒100-0001 東京都千代田区千代田 1-1\n株式会社サンプル 営業部".to_owned(),
                source_app: "Microsoft Edge".to_owned(),
                timestamp_label: "今日 12:50".to_owned(),
                created_unix: None,
                date_group: "今日".to_owned(),
                size_label: "78 B".to_owned(),
                dimensions: None,
                color_rgba: None,
                pinned: false,
                file_missing: false,
            },
            ClipboardEntry {
                id: "clip:3".into(),
                kind: ClipboardTypeFilter::Text,
                title: "お世話になっております。見積書を送付いたします。".to_owned(),
                full_text: "お世話になっております。\nご依頼いただきました見積書を送付いたします。\nご確認のほどよろしくお願いいたします。".to_owned(),
                source_app: "Outlook".to_owned(),
                timestamp_label: "今日 12:48".to_owned(),
                created_unix: None,
                date_group: "今日".to_owned(),
                size_label: "112 B".to_owned(),
                dimensions: None,
                color_rgba: None,
                pinned: false,
                file_missing: false,
            },
            ClipboardEntry {
                id: "clip:4".into(),
                kind: ClipboardTypeFilter::Color,
                title: "#1F4E79".to_owned(),
                full_text: "#1F4E79".to_owned(),
                source_app: "Figma".to_owned(),
                timestamp_label: "今日 12:47".to_owned(),
                created_unix: None,
                date_group: "今日".to_owned(),
                size_label: "7 B".to_owned(),
                dimensions: None,
                color_rgba: Some([0x1F, 0x4E, 0x79, 0xFF]),
                pinned: false,
                file_missing: false,
            },
            ClipboardEntry {
                id: "clip:5".into(),
                kind: ClipboardTypeFilter::Image,
                title: "画像 (売上推移_2026年度.png)".to_owned(),
                full_text: "1200×800 PNG 画像".to_owned(),
                source_app: "エクスプローラー".to_owned(),
                timestamp_label: "今日 12:46".to_owned(),
                created_unix: None,
                date_group: "今日".to_owned(),
                size_label: "16 KB".to_owned(),
                dimensions: Some("1200×800".to_owned()),
                color_rgba: None,
                pinned: false,
                file_missing: false,
            },
            ClipboardEntry {
                id: "clip:6".into(),
                kind: ClipboardTypeFilter::Link,
                title: "https://portal.example.com/sales/2026".to_owned(),
                full_text: "https://portal.example.com/sales/2026".to_owned(),
                source_app: "Microsoft Edge".to_owned(),
                timestamp_label: "昨日 18:10".to_owned(),
                created_unix: None,
                date_group: "昨日".to_owned(),
                size_label: "37 B".to_owned(),
                dimensions: None,
                color_rgba: None,
                pinned: false,
                file_missing: false,
            },
        ];

        let snippets = vec![
            SnippetEntry {
                id: "snip:thx".into(),
                name: "お礼".to_owned(),
                keyword: Some(";thx".to_owned()),
                template: "お世話になっております。\n本日はお時間をいただき、ありがとうございました。".to_owned(),
                shared: false,
                enabled: true,
                show_confirmation: false,
                arguments: Vec::new(),
            },
            SnippetEntry {
                id: "snip:mtg".into(),
                name: "会議の案内".to_owned(),
                keyword: Some(";mtg".to_owned()),
                template: "件名: {件名} のご案内\n日時: {date} 14:00〜15:00\n場所: {会議室}\nよろしくお願いいたします。".to_owned(),
                shared: false,
                enabled: true,
                show_confirmation: false,
                arguments: vec![
                    ArgumentSpec {
                        name: "件名".to_owned(),
                        placeholder: "定例会議".to_owned(),
                        required: true,
                        choices: Vec::new(),
                        initial_value: String::new(),
                    },
                    ArgumentSpec {
                        name: "会議室".to_owned(),
                        placeholder: "選択".to_owned(),
                        required: true,
                        choices: vec!["第1会議室".to_owned(), "第2会議室".to_owned(), "オンライン (Teams)".to_owned()],
                        initial_value: "第1会議室".to_owned(),
                    },
                ],
            },
            SnippetEntry {
                id: "snip:sig".into(),
                name: "署名".to_owned(),
                keyword: Some(";sig".to_owned()),
                template: "――――――――――――――――――――\n株式会社サンプル 営業部\n山田 太郎\nMail: yamada@example.com\n――――――――――――――――――――".to_owned(),
                shared: true,
                enabled: true,
                show_confirmation: false,
                arguments: Vec::new(),
            },
            SnippetEntry {
                id: "snip:inv".into(),
                name: "請求書送付".to_owned(),
                keyword: Some(";inv".to_owned()),
                template: "いつも大変お世話になっております。\n{月}分の請求書を添付にてお送りいたします。".to_owned(),
                shared: true,
                enabled: true,
                show_confirmation: false,
                arguments: Vec::new(),
            },
        ];

        let tasks = vec![
            TaskEntry {
                id: "task:1".into(),
                text: "A 社の見積書を 10/9 までに提出する".to_owned(),
                completed: false,
                due_label: Some("10/9".to_owned()),
                note_id: "note:1".to_owned(),
                note_title: "営業定例 10/6".to_owned(),
            },
            TaskEntry {
                id: "task:2".into(),
                text: "経費精算を 10/31 までに申請する".to_owned(),
                completed: false,
                due_label: Some("10/31".to_owned()),
                note_id: "note:1".to_owned(),
                note_title: "営業定例 10/6".to_owned(),
            },
            TaskEntry {
                id: "task:3".into(),
                text: "新サービス提案書 v3 のレビュー依頼を送る".to_owned(),
                completed: true,
                due_label: Some("昨日".to_owned()),
                note_id: "note:2".to_owned(),
                note_title: "Q4 企画メモ".to_owned(),
            },
        ];

        let notes = vec![
            NoteDocument {
                id: "note:1".into(),
                title: "営業定例 10/6".to_owned(),
                body: "# 営業定例 10/6\n\n- A 社の見積を 10/9 までに提出\n- 経費精算の締めは 10/31\n\n保存は、自動。".to_owned(),
                updated_label: "今日 12:40".to_owned(),
                read_error: None,
                stamp: None,
            },
            NoteDocument {
                id: "note:2".into(),
                title: "Q4 企画メモ".to_owned(),
                body: "# Q4 企画メモ\n\n## 優先タスク\n- Liquid Glass UI の実機検証\n- 日本語 IME 変換中のキー処理確認\n\n`cargo test --workspace` で検証する。".to_owned(),
                updated_label: "昨日 17:15".to_owned(),
                read_error: None,
                stamp: None,
            },
        ];

        let tile_tabs = vec![
            TileTab {
                id: "tab:often".into(),
                name: "よく使う".to_owned(),
                columns: 5,
                rows: 3,
                size: TileSize::Standard,
                slots: vec![
                    Some(TileSlot {
                        folder: None,
                        name: "営業部".into(),
                        path: "W:\\営業部".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "売上".into(),
                        path: "W:\\営業部\\売上".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "見積".into(),
                        path: "W:\\営業部\\見積".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "経理".into(),
                        path: "W:\\経理".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "経費精算".into(),
                        path: "W:\\経理\\経費精算".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "人事".into(),
                        path: "W:\\人事".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "総務".into(),
                        path: "W:\\総務".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "規程".into(),
                        path: "W:\\総務\\規程".into(),
                        icon: IconHint::Folder,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "社内ポータル".into(),
                        path: "https://portal.example.com".into(),
                        icon: IconHint::Browser,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "勤怠システム".into(),
                        path: "https://time.example.com".into(),
                        icon: IconHint::Browser,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "経費精算システム".into(),
                        path: "https://expense.example.com".into(),
                        icon: IconHint::Browser,
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "就業規則".into(),
                        path: "W:\\総務\\就業規則.pdf".into(),
                        icon: IconHint::FileExt("pdf".into()),
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "売上推移".into(),
                        path: "W:\\営業部\\売上\\売上推移_2026年度.png".into(),
                        icon: IconHint::FileExt("png".into()),
                    }),
                    None,
                    None,
                ],
            },
            TileTab {
                id: "tab:dev".into(),
                name: "開発".to_owned(),
                columns: 5,
                rows: 3,
                size: TileSize::Standard,
                slots: vec![
                    Some(TileSlot {
                        folder: None,
                        name: "VS Code".into(),
                        path: "Code.exe".into(),
                        icon: IconHint::AppBadge {
                            monogram: "VS".into(),
                            tone: TileTone::Blue,
                        },
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "Terminal".into(),
                        path: "wt.exe".into(),
                        icon: IconHint::AppBadge {
                            monogram: ">_".into(),
                            tone: TileTone::Ink,
                        },
                    }),
                    Some(TileSlot {
                        folder: None,
                        name: "Friday Rune".into(),
                        path: "C:\\Users\\hru00\\Desktop\\Project\\fridayrune".into(),
                        icon: IconHint::Folder,
                    }),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                ],
            },
        ];

        let switcher_windows = vec![
            SwitcherWindowItem {
                id: "w1".into(),
                title: "fridayrune — Visual Studio Code".into(),
                app_name: "VS Code".into(),
                exe_path: None,
                tone: TileTone::Blue,
                aspect_ratio: 160,
                badge_key: "1".into(),
                minimized: false,
                monitor: 1,
                native_size: None,
            },
            SwitcherWindowItem {
                id: "w2".into(),
                title: "PowerShell — cargo run".into(),
                app_name: "Windows Terminal".into(),
                exe_path: None,
                tone: TileTone::Ink,
                aspect_ratio: 150,
                badge_key: "2".into(),
                minimized: false,
                monitor: 1,
                native_size: None,
            },
            SwitcherWindowItem {
                id: "w3".into(),
                title: "社内ポータル — Microsoft Edge".into(),
                app_name: "Microsoft Edge".into(),
                exe_path: None,
                tone: TileTone::Teal,
                aspect_ratio: 165,
                badge_key: "3".into(),
                minimized: false,
                monitor: 1,
                native_size: None,
            },
            SwitcherWindowItem {
                id: "w4".into(),
                title: "営業定例 10/6 — Friday Notes".into(),
                app_name: "Friday Notes".into(),
                exe_path: None,
                tone: TileTone::Amber,
                aspect_ratio: 140,
                badge_key: "4".into(),
                minimized: false,
                monitor: 2,
                native_size: None,
            },
            SwitcherWindowItem {
                id: "w5".into(),
                title: "W:\\営業部\\見積 — エクスプローラー".into(),
                app_name: "エクスプローラー".into(),
                exe_path: None,
                tone: TileTone::Orange,
                aspect_ratio: 155,
                badge_key: "5".into(),
                minimized: true,
                monitor: 2,
                native_size: None,
            },
        ];

        let ai_turns = vec![AiTurn {
            question: "次の文を日本語で簡潔に要約してください。\n\n[対象の文]\n10/6 営業定例の議事メモ: A 社の見積は 10/9 までに提出する。経費精算の締めは 10/31。新サービスの提案書は v3 で確定し、来週の定例で共有する。".to_owned(),
            answer_markdown: "10/9までA社の見積提出、10/31経費精算締め、新サービス提案書v3は来週定例で共有。".to_owned(),
            provider: "Ollama (モック応答)".to_owned(),
            status: AiTurnStatus::Done,
        }];

        Self {
            settings: FridaySettings::default(),
            launcher_items,
            file_items,
            clipboard,
            snippets,
            tasks,
            notes,
            tile_tabs,
            switcher_windows,
            ai_turns,
            simulate_content_loading: false,
            simulate_share_disconnected: false,
            simulate_tiles_read_only: false,
            simulate_tiles_save_error: None,
            tiles_saved: None,
        }
    }

    fn match_title(title: &str, query: &str) -> Option<Vec<MatchRange>> {
        let q = query.trim();
        if q.is_empty() {
            return Some(Vec::new());
        }
        let lower_title = title.to_lowercase();
        let lower_q = q.to_lowercase();
        if let Some(pos) = lower_title.find(&lower_q) {
            // Map byte positions conservatively (safe when ASCII/CJK casing preserves byte length).
            if pos + lower_q.len() <= title.len()
                && title.is_char_boundary(pos)
                && title.is_char_boundary(pos + lower_q.len())
            {
                return Some(vec![MatchRange {
                    start: pos,
                    end: pos + lower_q.len(),
                }]);
            }
            return Some(Vec::new());
        }
        // Subsequence fuzzy match (e.g. `hkk` -> `hokoku.xlsx`)
        let mut ranges = Vec::new();
        let mut q_chars = lower_q.chars().peekable();
        for (byte_idx, ch) in title.char_indices() {
            let low = ch.to_lowercase().next().unwrap_or(ch);
            if q_chars.peek() == Some(&low) {
                ranges.push(MatchRange {
                    start: byte_idx,
                    end: byte_idx + ch.len_utf8(),
                });
                q_chars.next();
            }
        }
        if q_chars.peek().is_none() {
            Some(ranges)
        } else {
            None
        }
    }

    fn build_fallbacks(query: &str) -> Vec<SearchItem> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let section =
            crate::palette::fallback_section_title(q, crate::palette::FALLBACK_TITLE_QUERY_LIMIT);
        vec![
            SearchItem {
                id: "fb:google".into(),
                kind: ItemKind::WebFallback,
                title: "Google で検索".to_owned(),
                location: None,
                target_path: format!("https://www.google.com/search?q={q}"),
                section: section.clone(),
                icon: IconHint::Browser,
                pinned: false,
                primary_action_label: "Web で検索".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: "fb:files".into(),
                kind: ItemKind::FileSearchFallback,
                title: "ファイルを検索".to_owned(),
                location: None,
                target_path: format!("friday://files?q={q}"),
                section: section.clone(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F3AF}',
                    tone: Some(TileTone::Teal),
                },
                pinned: false,
                primary_action_label: "ファイルを検索".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::FileSearch),
                opens_window: None,
            },
            SearchItem {
                id: "fb:ai".into(),
                kind: ItemKind::AiFallback,
                title: "AI に聞く".to_owned(),
                location: None,
                target_path: format!("friday://ai?q={q}"),
                section,
                icon: IconHint::Glyph {
                    codepoint: '\u{EB34}',
                    tone: Some(TileTone::Purple),
                },
                pinned: false,
                primary_action_label: "AI に聞く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Ai),
                opens_window: None,
            },
        ]
    }
}

impl SearchService for MockBackend {
    fn search_launcher(&self, generation: u64, query: &str, simulate_empty: bool) -> SearchPage {
        if simulate_empty && query.trim().is_empty() {
            return SearchPage {
                generation,
                status: SearchStatus::EmptyGettingStarted,
                items: Vec::new(),
                fallbacks: Vec::new(),
                total_count: 0,
                status_notice: None,
            };
        }
        let q = query.trim();
        let mut items = Vec::new();
        for src in &self.launcher_items {
            if q.is_empty() {
                if src.section == "よく使う項目" || src.kind == ItemKind::Application {
                    items.push(src.clone());
                }
            } else if let Some(ranges) = Self::match_title(&src.title, q) {
                let mut hit = src.clone();
                hit.section = "検索結果".to_owned();
                hit.match_ranges = ranges;
                items.push(hit);
            } else if src
                .location
                .as_deref()
                .is_some_and(|loc| loc.to_lowercase().contains(&q.to_lowercase()))
            {
                let mut hit = src.clone();
                hit.section = "検索結果".to_owned();
                items.push(hit);
            }
        }
        let fallbacks = Self::build_fallbacks(q);
        let status = if self.simulate_share_disconnected {
            SearchStatus::ShareDisconnected
        } else if !q.is_empty() && items.is_empty() {
            SearchStatus::EmptyNoResults
        } else {
            SearchStatus::Ready
        };
        SearchPage {
            generation,
            status,
            total_count: items.len(),
            items,
            fallbacks,
            status_notice: self.simulate_share_disconnected.then(|| {
                "共有フォルダ W:\\営業部 に接続できません（キャッシュ結果を表示中）".to_owned()
            }),
        }
    }

    fn search_files(
        &self,
        generation: u64,
        query: &str,
        filter: FileTypeFilter,
        _folder_scope: Option<&str>,
    ) -> SearchPage {
        let q = query.trim();
        if self.simulate_content_loading || q.eq_ignore_ascii_case("content:loading") {
            return SearchPage {
                generation,
                status: SearchStatus::LoadingContent,
                items: Vec::new(),
                fallbacks: Vec::new(),
                total_count: 0,
                status_notice: Some("本文を検索しています…".to_owned()),
            };
        }
        let effective_q = crate::file_search::content_query(q)
            .map(str::trim)
            .unwrap_or(q);
        let mut items = Vec::new();
        for src in &self.file_items {
            let kind_ok = match filter {
                FileTypeFilter::All => true,
                FileTypeFilter::Folder => src.kind == ItemKind::Folder,
                FileTypeFilter::Image => {
                    matches!(&src.icon, IconHint::FileExt(e) if e == "png" || e == "jpg")
                }
                FileTypeFilter::Document => {
                    matches!(&src.icon, IconHint::FileExt(e) if e == "md" || e == "xlsx" || e == "pdf")
                }
                FileTypeFilter::Audio | FileTypeFilter::Video | FileTypeFilter::Archive => false,
            };
            if !kind_ok {
                continue;
            }
            if effective_q.is_empty() {
                items.push(src.clone());
            } else if let Some(ranges) = Self::match_title(&src.title, effective_q) {
                let mut hit = src.clone();
                hit.match_ranges = ranges;
                items.push(hit);
            }
        }
        let status = if items.is_empty() && !effective_q.is_empty() {
            SearchStatus::EmptyNoResults
        } else {
            SearchStatus::Ready
        };
        SearchPage {
            generation,
            status,
            total_count: items.len(),
            items,
            fallbacks: Vec::new(),
            status_notice: None,
        }
    }

    fn search_clipboard(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        let q = query.trim().to_lowercase();
        self.clipboard
            .iter()
            .filter(|e| filter == ClipboardTypeFilter::All || e.kind == filter)
            .filter(|e| {
                q.is_empty()
                    || e.title.to_lowercase().contains(&q)
                    || e.full_text.to_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    fn search_snippets(&self, query: &str) -> Vec<SnippetEntry> {
        let q = query.trim().to_lowercase();
        self.snippets
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.name.to_lowercase().contains(&q)
                    || s.keyword
                        .as_deref()
                        .is_some_and(|k| k.to_lowercase().contains(&q))
                    || s.template.to_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    fn search_tasks(&self, query: &str, show_completed: bool) -> Vec<TaskEntry> {
        let q = query.trim().to_lowercase();
        self.tasks
            .iter()
            .filter(|t| show_completed || !t.completed)
            .filter(|t| {
                q.is_empty()
                    || t.text.to_lowercase().contains(&q)
                    || t.note_title.to_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }
}

impl PreviewService for MockBackend {
    fn preview_file(&self, id: &ItemId, content_query: Option<&str>) -> PreviewData {
        let Some(item) = self.file_items.iter().find(|f| &f.id == id) else {
            return PreviewData {
                title: String::new(),
                content: PreviewContent::None,
                info: Vec::new(),
            };
        };

        let content = match &item.icon {
            IconHint::Folder => PreviewContent::Folder {
                items: vec![
                    FolderChildPreview {
                        name: "見積依頼メモ.md".into(),
                        is_dir: false,
                        ext: "md".into(),
                    },
                    FolderChildPreview {
                        name: "見積書テンプレート.xlsx".into(),
                        is_dir: false,
                        ext: "xlsx".into(),
                    },
                    FolderChildPreview {
                        name: "見積書_A社_2026-10.xlsx".into(),
                        is_dir: false,
                        ext: "xlsx".into(),
                    },
                    FolderChildPreview {
                        name: "見積書_B社_2026-10.xlsx".into(),
                        is_dir: false,
                        ext: "xlsx".into(),
                    },
                    FolderChildPreview {
                        name: "旧版アーカイブ".into(),
                        is_dir: true,
                        ext: String::new(),
                    },
                ],
                remaining_count: 12,
            },
            IconHint::FileExt(ext) if ext == "png" => PreviewContent::ImageMock {
                caption: "Sales 2026 (モック画像プレビュー)".to_owned(),
                width: 1200,
                height: 800,
                accent_bars: vec![0.58, 0.65, 0.62, 0.69, 0.73, 0.94],
            },
            _ => {
                let text = "# 売上メモ (2026年10月)\n\n- 9月実績: 12,480,000 円 (前月比 +14.2%)\n- A社 見積案件: 10/9 提出予定\n- 重点施策: 新サービス提案書 v3 の展開\n- 担当者: 営業1課 山田 / 佐藤".to_owned();
                let mut matches = Vec::new();
                if let Some(q) = content_query.map(str::trim).filter(|s| !s.is_empty()) {
                    let mut start = 0;
                    while let Some(pos) = text[start..].find(q) {
                        let abs = start + pos;
                        matches.push(MatchRange {
                            start: abs,
                            end: abs + q.len(),
                        });
                        start = abs + q.len();
                    }
                }
                PreviewContent::Text {
                    content: text,
                    matches,
                    active_match: 0,
                    matches_truncated: false,
                }
            }
        };

        let kind_desc = match &item.icon {
            IconHint::Folder => "ファイル フォルダ",
            IconHint::FileExt(e) if e == "png" => "PNG ファイル",
            IconHint::FileExt(e) if e == "xlsx" => "Excel ワークシート",
            _ => "Markdown ドキュメント",
        };
        PreviewData {
            title: item.title.clone(),
            content,
            info: vec![
                InfoRow {
                    label: "名前".into(),
                    value: item.title.clone(),
                },
                InfoRow {
                    label: "場所".into(),
                    value: item.location.clone().unwrap_or_else(|| "W:\\営業部".into()),
                },
                InfoRow {
                    label: "種類".into(),
                    value: kind_desc.into(),
                },
                InfoRow {
                    label: "サイズ".into(),
                    value: if matches!(&item.icon, IconHint::Folder) {
                        "17 項目".into()
                    } else {
                        "13 KB".into()
                    },
                },
                InfoRow {
                    label: "更新日時".into(),
                    value: "2026/10/19 14:22".into(),
                },
            ],
        }
    }

    fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
        let Some(entry) = self.clipboard.iter().find(|c| &c.id == id) else {
            return PreviewData {
                title: String::new(),
                content: PreviewContent::None,
                info: Vec::new(),
            };
        };
        let content = if entry.file_missing {
            PreviewContent::MissingFile {
                message: "ファイルが移動または削除されています".into(),
            }
        } else if let Some(rgba) = entry.color_rgba {
            let [r, g, b, _] = rgba;
            PreviewContent::Color {
                rgba,
                hex: format!("#{r:02X}{g:02X}{b:02X}"),
                rgb: format!("rgb({r}, {g}, {b})"),
                hsl: "hsl(209, 59%, 29%)".into(),
            }
        } else if entry.kind == ClipboardTypeFilter::Image {
            PreviewContent::ImageMock {
                caption: "Sales 2026".into(),
                width: 1200,
                height: 800,
                accent_bars: vec![0.58, 0.65, 0.62, 0.69, 0.73, 0.94],
            }
        } else {
            PreviewContent::Text {
                content: entry.full_text.clone(),
                matches: Vec::new(),
                active_match: 0,
                matches_truncated: false,
            }
        };
        let mut info = vec![
            InfoRow {
                label: "コピー元".into(),
                value: entry.source_app.clone(),
            },
            InfoRow {
                label: "種類".into(),
                value: entry.kind.label().into(),
            },
        ];
        if let Some(dim) = &entry.dimensions {
            info.push(InfoRow {
                label: "大きさ".into(),
                value: dim.clone(),
            });
        }
        info.push(InfoRow {
            label: "サイズ".into(),
            value: entry.size_label.clone(),
        });
        info.push(InfoRow {
            label: "コピーした日時".into(),
            value: entry.timestamp_label.clone(),
        });
        PreviewData {
            title: entry.title.clone(),
            content,
            info,
        }
    }

    fn preview_snippet(&self, id: &ItemId) -> PreviewData {
        let Some(s) = self.snippets.iter().find(|s| &s.id == id) else {
            return PreviewData {
                title: String::new(),
                content: PreviewContent::None,
                info: Vec::new(),
            };
        };
        let mut info = vec![
            InfoRow {
                label: "名前".into(),
                value: s.name.clone(),
            },
            InfoRow {
                label: "キーワード".into(),
                value: s.keyword.clone().unwrap_or_else(|| "なし".into()),
            },
            InfoRow {
                label: "文字数".into(),
                value: s.template.chars().count().to_string(),
            },
        ];
        if s.shared {
            info.push(InfoRow {
                label: "種別".into(),
                value: "共有スニペット".into(),
            });
        }
        PreviewData {
            title: s.name.clone(),
            content: PreviewContent::Text {
                content: s.template.clone(),
                matches: Vec::new(),
                active_match: 0,
                matches_truncated: false,
            },
            info,
        }
    }
}

impl ActionService for MockBackend {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
        if id.0.starts_with("fb:") || id.0.starts_with("fallback:") {
            let open_label = if id.0.starts_with("fb:files") || id.0.starts_with("fallback:files:")
            {
                "ファイルを検索"
            } else if id.0.starts_with("fb:ai") || id.0.starts_with("fallback:ai:") {
                "AI に聞く"
            } else if id.0.starts_with("fallback:ql:") {
                "Quicklink を開く"
            } else {
                "Web で検索"
            };
            return vec![
                ActionEntry {
                    id: "open".into(),
                    label: open_label.into(),
                    glyph: '\u{F583}',
                    shortcut: vec!["↵".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "open-fallback-settings".into(),
                    label: "検索アクションを設定…".into(),
                    glyph: '\u{F6AA}',
                    shortcut: vec![],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: true,
                },
            ];
        }
        match mode {
            PaletteMode::Clipboard => vec![
                ActionEntry {
                    id: "paste".into(),
                    label: "アクティブなアプリに貼り付け".into(),
                    glyph: '\u{F2D6}',
                    shortcut: vec!["↵".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "copy-text".into(),
                    label: "クリップボードにコピー".into(),
                    glyph: '\u{F32C}',
                    shortcut: vec!["Ctrl".into(), "↵".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "paste_plain".into(),
                    label: "プレーンテキストで貼り付け".into(),
                    glyph: '\u{E36A}',
                    shortcut: vec!["Ctrl".into(), "Shift".into(), "↵".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "paste-keep-open".into(),
                    label: "開いたまま貼り付け".into(),
                    glyph: '\u{EE5E}',
                    shortcut: vec!["Alt".into(), "↵".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "pin".into(),
                    label: "ピン留めを切り替え".into(),
                    glyph: '\u{F602}',
                    shortcut: vec!["Ctrl".into(), ".".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: true,
                },
                ActionEntry {
                    id: "delete_clip".into(),
                    label: "項目を削除".into(),
                    glyph: '\u{F34D}',
                    shortcut: vec!["Ctrl".into(), "Del".into()],
                    destructive: true,
                    requires_confirm: true,
                    separator_before: true,
                },
            ],
            PaletteMode::Snippets => vec![
                ActionEntry {
                    id: "paste_snippet".into(),
                    label: "スニペットを貼り付け".into(),
                    glyph: '\u{F2D6}',
                    shortcut: vec!["↵".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "copy_snippet".into(),
                    label: "テンプレートをコピー".into(),
                    glyph: '\u{F32C}',
                    shortcut: vec!["Ctrl".into(), "Shift".into(), "C".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "edit_snippet".into(),
                    label: "スニペットを編集".into(),
                    glyph: '\u{F3DE}',
                    shortcut: vec!["Ctrl".into(), "E".into()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: true,
                },
            ],
            PaletteMode::Tasks => {
                let done = self
                    .tasks
                    .iter()
                    .find(|t| &t.id == id)
                    .is_some_and(|t| t.completed);
                vec![
                    ActionEntry {
                        id: "toggle-task".into(),
                        label: if done {
                            "未完了に戻す"
                        } else {
                            "済みにする"
                        }
                        .into(),
                        glyph: if done { '\u{F291}' } else { '\u{F28D}' },
                        shortcut: vec!["↵".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "open-note".into(),
                        label: "ノートを開く".into(),
                        glyph: '\u{F56C}',
                        shortcut: vec!["Tab".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "toggle-completed-tasks".into(),
                        label: "済みも見る / 済みを隠す".into(),
                        glyph: '\u{ECDA}',
                        shortcut: vec!["Ctrl".into(), "D".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                ]
            }
            PaletteMode::FileSearch => {
                let item = self.file_items.iter().find(|i| &i.id == id);
                let is_folder = item.is_some_and(|i| i.kind == ItemKind::Folder);
                let open_label = item
                    .map(|i| crate::palette::kind_open_verb(i.kind))
                    .unwrap_or("ファイルを開く");
                let mut actions = vec![
                    ActionEntry {
                        id: "open".into(),
                        label: open_label.into(),
                        glyph: '\u{F583}',
                        shortcut: vec!["↵".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "reveal".into(),
                        label: "エクスプローラーで表示".into(),
                        glyph: '\u{F419}',
                        shortcut: vec!["Ctrl".into(), "↵".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                ];
                if is_folder {
                    actions.push(ActionEntry {
                        id: "enter-folder".into(),
                        label: "フォルダの中を見る".into(),
                        glyph: '\u{F182}',
                        shortcut: vec!["Tab".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                actions.extend([
                    ActionEntry {
                        id: "quicklook".into(),
                        label: "大きく表示".into(),
                        glyph: '\u{E5F3}',
                        shortcut: vec!["Ctrl".into(), "Y".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "copy-file".into(),
                        label: "ファイルをコピー".into(),
                        glyph: '\u{F32C}',
                        shortcut: vec!["Ctrl".into(), "C".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                    ActionEntry {
                        id: "copy_path".into(),
                        label: "パスをコピー".into(),
                        glyph: '\u{F32C}',
                        shortcut: vec!["Ctrl".into(), "Shift".into(), "C".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "copy_name".into(),
                        label: "名前をコピー".into(),
                        glyph: '\u{F32C}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "trash".into(),
                        label: "ゴミ箱へ移動".into(),
                        glyph: '\u{F34D}',
                        shortcut: vec!["Ctrl".into(), "Del".into()],
                        destructive: true,
                        requires_confirm: true,
                        separator_before: true,
                    },
                ]);
                actions
            }
            _ => {
                let item = self.launcher_items.iter().find(|i| &i.id == id);
                let is_danger = id.0 == "sys:restart";
                let pinned = item.is_some_and(|i| i.pinned);
                let is_folder = item.is_some_and(|i| i.kind == ItemKind::Folder);
                let can_reveal =
                    item.is_none_or(|i| crate::palette::can_reveal_kind(i.kind, &i.target_path));
                let open_label = if is_danger {
                    "PC を再起動".to_owned()
                } else {
                    item.map(|i| i.primary_action_label.clone())
                        .unwrap_or_else(|| "開く".to_owned())
                };
                let mut actions = vec![ActionEntry {
                    id: "open".into(),
                    label: open_label,
                    glyph: '\u{F583}',
                    shortcut: vec!["↵".into()],
                    destructive: is_danger,
                    requires_confirm: is_danger,
                    separator_before: false,
                }];
                if can_reveal {
                    actions.push(ActionEntry {
                        id: "reveal".into(),
                        label: "エクスプローラーで表示".into(),
                        glyph: '\u{F419}',
                        shortcut: vec!["Ctrl".into(), "↵".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                if is_folder {
                    actions.push(ActionEntry {
                        id: "enter-folder".into(),
                        label: "フォルダの中を見る".into(),
                        glyph: '\u{F182}',
                        shortcut: vec!["Tab".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                actions.extend([
                    ActionEntry {
                        id: "copy_path".into(),
                        label: "パスをコピー".into(),
                        glyph: '\u{F32C}',
                        shortcut: vec!["Ctrl".into(), "Shift".into(), "C".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                    ActionEntry {
                        id: "copy_name".into(),
                        label: "名前をコピー".into(),
                        glyph: '\u{F32C}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "favorite".into(),
                        label: if pinned {
                            "お気に入りから外す"
                        } else {
                            "お気に入りに追加"
                        }
                        .into(),
                        glyph: if pinned { '\u{F71B}' } else { '\u{F710}' },
                        shortcut: vec!["Ctrl".into(), "Shift".into(), "F".into()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                ]);
                actions
            }
        }
    }

    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        if matches!(action_id, "trash" | "delete_clip") && !confirmed {
            return ActionResult::NeedsConfirmation {
                title: "削除の確認".to_owned(),
                message: format!(
                    "対象 ({}) を削除しますか？（モック動作のため実ファイルは削除されません）",
                    target.0
                ),
                confirm_label: "削除".to_owned(),
                destructive: true,
            };
        }
        if action_id == "open" && target.0 == "sys:restart" && !confirmed {
            return ActionResult::NeedsConfirmation {
                title: "PC を再起動しますか？".to_owned(),
                message:
                    "作業中のデータは保存してください。（モック動作のため実際には再起動しません）"
                        .to_owned(),
                confirm_label: "再起動".to_owned(),
                destructive: true,
            };
        }
        match action_id {
            "pin" => {
                let pinned = self.toggle_pin_clipboard(target);
                ActionResult::Success {
                    notice: if pinned {
                        "ピン留めしました"
                    } else {
                        "ピン留めを外しました"
                    }
                    .to_owned(),
                }
            }
            "favorite" => {
                let fav = self.toggle_favorite_item(target);
                ActionResult::Success {
                    notice: if fav {
                        "お気に入りに追加しました"
                    } else {
                        "お気に入りから外しました"
                    }
                    .to_owned(),
                }
            }
            "copy_path" | "copy-path" => ActionResult::Success {
                notice: "パスをコピーしました（モック）".to_owned(),
            },
            "copy_name" | "copy-name" => ActionResult::Success {
                notice: "名前をコピーしました（モック）".to_owned(),
            },
            "copy-file" => ActionResult::Success {
                notice: "ファイルをコピーしました（モック）".to_owned(),
            },
            "paste" | "paste_plain" | "paste_snippet" | "paste-keep-open" => {
                ActionResult::Success {
                    notice: "元のアプリへ貼り付けました（モック）".to_owned(),
                }
            }
            "toggle-task" => {
                let done = match self.toggle_task_completed(target) {
                    Ok(done) => done,
                    Err(message) => return ActionResult::Error { message },
                };
                ActionResult::Success {
                    notice: if done {
                        "済みにしました"
                    } else {
                        "未完了に戻しました"
                    }
                    .to_owned(),
                }
            }
            "delete_clip" => {
                self.clipboard.retain(|c| &c.id != target);
                ActionResult::Success {
                    notice: "履歴から削除しました（モック）".to_owned(),
                }
            }
            "trash" => ActionResult::Success {
                notice: "ゴミ箱へ移動しました（モック）".to_owned(),
            },
            _ => ActionResult::Success {
                notice: format!("操作を実行しました: {action_id}（モック）"),
            },
        }
    }
}

impl WorkspaceService for MockBackend {
    fn settings(&self) -> &FridaySettings {
        &self.settings
    }

    fn settings_mut(&mut self) -> &mut FridaySettings {
        &mut self.settings
    }

    fn notes(&self) -> &[NoteDocument] {
        &self.notes
    }

    fn notes_mut(&mut self) -> &mut Vec<NoteDocument> {
        &mut self.notes
    }

    fn tile_tabs(&self) -> &[TileTab] {
        &self.tile_tabs
    }

    fn tile_tabs_mut(&mut self) -> &mut Vec<TileTab> {
        &mut self.tile_tabs
    }

    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        &self.switcher_windows
    }

    fn ai_turns(&self) -> &[AiTurn] {
        &self.ai_turns
    }

    fn ask_ai(&mut self, prompt: &str) {
        let q = prompt.trim();
        if q.is_empty() {
            return;
        }
        self.ai_turns.push(AiTurn {
            question: q.to_owned(),
            answer_markdown: format!(
                "### モック回答\n\n「{q}」を受け付けました。\n- Phase 2 では UI 検証用のモック応答を返しています。\n- 実プロバイダー（Ollama / Claude / Codex / ChatGPT / M365 Copilot）は Phase 5 で接続します。"
            ),
            provider: "Ollama (モック応答)".to_owned(),
            status: AiTurnStatus::Done,
        });
    }

    fn toggle_pin_clipboard(&mut self, id: &ItemId) -> bool {
        if let Some(item) = self.clipboard.iter_mut().find(|c| &c.id == id) {
            item.pinned = !item.pinned;
            item.date_group = if item.pinned {
                "ピン留め"
            } else {
                "今日"
            }
            .to_owned();
            return item.pinned;
        }
        false
    }

    fn toggle_favorite_item(&mut self, id: &ItemId) -> bool {
        if let Some(item) = self.launcher_items.iter_mut().find(|i| &i.id == id) {
            item.pinned = !item.pinned;
            return item.pinned;
        }
        false
    }

    fn toggle_task_completed(&mut self, id: &ItemId) -> Result<bool, String> {
        let task = self
            .tasks
            .iter_mut()
            .find(|t| &t.id == id)
            .ok_or_else(|| "このタスクは見つかりません".to_owned())?;
        task.completed = !task.completed;
        Ok(task.completed)
    }
}

impl FridayBackend for MockBackend {
    fn fallback_destinations(&self) -> Vec<(String, String)> {
        use crate::palette::{FallbackEntry, FallbackKind, order_and_filter_fallbacks};
        let entries = [
            ("web", "Google で検索", FallbackKind::WebSearch),
            ("files", "ファイルを検索", FallbackKind::FileSearch),
            ("ai", "AI に聞く", FallbackKind::Ai),
        ]
        .map(|(id, title, kind)| FallbackEntry {
            id: id.to_owned(),
            kind,
            title: title.to_owned(),
            link: None,
        });
        order_and_filter_fallbacks(entries.to_vec(), &self.settings.fallbacks_order, &[])
            .into_iter()
            .map(|e| (e.id, e.title))
            .collect()
    }

    fn application_rows(&self) -> Vec<(String, String)> {
        [
            ("app:code.lnk", "Visual Studio Code"),
            ("store:Calc_8w!App", "電卓"),
        ]
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .to_vec()
    }

    fn registered_browsers(&self) -> Vec<(String, String)> {
        vec![
            ("Google Chrome".to_owned(), "Google Chrome".to_owned()),
            ("Microsoft Edge".to_owned(), "Microsoft Edge".to_owned()),
        ]
    }

    fn clear_ai_conversation(&mut self) {
        self.ai_turns.clear();
    }

    fn set_simulate_content_loading(&mut self, enabled: bool) {
        self.simulate_content_loading = enabled;
    }

    fn tiles_read_only(&self) -> bool {
        self.simulate_tiles_read_only
    }

    fn notify_tiles_changed(&mut self) -> Result<(), String> {
        if let Some(error) = self.simulate_tiles_save_error.clone() {
            if let Some(saved) = self.tiles_saved.clone() {
                self.tile_tabs = saved;
            }
            return Err(error);
        }
        self.tiles_saved = Some(self.tile_tabs.clone());
        Ok(())
    }

    fn set_simulate_share_disconnected(&mut self, enabled: bool) {
        self.simulate_share_disconnected = enabled;
    }

    fn expand_snippet(
        &self,
        id: &ItemId,
        values: &std::collections::HashMap<String, String>,
    ) -> Option<crate::template::SnippetExpansion> {
        let snip = self.snippets.iter().find(|s| &s.id == id)?;
        let to_ref = |s: &SnippetEntry| crate::template::SnippetRef {
            id: s.id.0.clone(),
            name: s.name.clone(),
            text: s.template.clone(),
            keyword: s.keyword.clone(),
            enabled: true,
            show_confirmation: s.show_confirmation,
            is_shared: s.shared,
        };
        let lib: Vec<crate::template::SnippetRef> = self.snippets.iter().map(to_ref).collect();
        let target = to_ref(snip);
        let ctx = crate::template::SnippetContext {
            clipboard_history: self.clipboard.iter().map(|c| c.full_text.clone()).collect(),
            selection: String::new(),
            now: crate::template::LocalDateTime {
                year: 2026,
                month: 12,
                day: 1,
                hour: 10,
                minute: 30,
                second: 0,
            },
            locale: "ja-JP".to_owned(),
            fixed_uuid: None,
        };
        Some(crate::template::snippet_expand(&target, &lib, &ctx, values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_search_highlights_japanese_query() {
        let mock = MockBackend::new();
        let page = mock.search_launcher(1, "見積", false);
        assert_eq!(page.status, SearchStatus::Ready);
        assert!(page.items.len() >= 4);
        assert!(!page.fallbacks.is_empty());
        assert!(!page.items[0].match_ranges.is_empty());
    }

    #[test]
    fn destructive_action_requires_confirmation_first() {
        let mut mock = MockBackend::new();
        let target = ItemId::from("file:mitsumori_memo");
        let first = mock.execute("trash", &target, false);
        assert!(matches!(
            first,
            ActionResult::NeedsConfirmation {
                destructive: true,
                ..
            }
        ));
        let second = mock.execute("trash", &target, true);
        assert!(matches!(second, ActionResult::Success { .. }));
    }
}
