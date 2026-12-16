//! Settings catalog (`Ui/SettingsCatalog.cs` parity): 4 sections × 21 categories with tone, glyph,
//! availability and summary, plus every row's title / subtitle / control. Pages render from these
//! tables and the sidebar search indexes the same tables, so every row is searchable by construction.

use friday_core::models::TileTone;
use friday_core::settings::FridaySettings;

use crate::glyphs;
use crate::state::{AcrylicParam, HotkeyTarget, SettingsCategory};

pub type BoolField = fn(&mut FridaySettings) -> &mut bool;

macro_rules! field {
    ($f:ident) => {{
        fn get(s: &mut FridaySettings) -> &mut bool {
            &mut s.$f
        }
        get as BoolField
    }};
}

/// Bespoke controls rendered by `controls::custom_control`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Custom {
    /// Shortcut Recorder for one global hotkey (`FridaySettings::*_hotkey`).
    Hotkey(HotkeyTarget),
    /// `FridaySettings::window_cycle_mode` (`WindowCycleMode::ALL`).
    CycleMode,
    /// Configured Quicklinks (`quicklinks`): name, link, enable switch, delete.
    QuicklinkList,
    /// 「Quicklink を追加…」 inline form (`save_quicklink`).
    AddQuicklink,
    /// Configured Commands (`custom_commands`): name, command line, enable state, delete.
    CommandList,
    /// 「Command を追加…」 inline form (`save_custom_command`).
    AddCommand,
    /// Snippet library (`search_snippets("")`): name, keyword, enable switch, delete.
    SnippetList,
    /// 「スニペットを追加…」 inline form (`save_snippet`).
    AddSnippet,
    /// Import panel: file picker, categories, preview, 「読み込む」, results (whole rows).
    ImportBackup,
    WindowMode,
    InterfaceSize,
    Theme,
    Palettes,
    SurfaceMaterial,
    Acrylic(AcrylicParam),
    PopToRoot,
    EscapeKeyBehavior,
    AiModel,
    /// Live index summary (`FridayBackend::index_status`): count subtitle + 走査中…/最新 badge.
    IndexStatus,
    /// 「今すぐ再走査する」 (`trigger_index_rescan`).
    Rescan,
    /// Registered search folders (path + 深さ, trash) rendered from `index_status`.
    Folders,
    /// 「フォルダを追加…」 inline path row (`add_registered_folder`).
    AddFolder,
    /// `FridaySettings::window_gap` (0 to 32 DIP).
    WindowGap,
    /// `FridaySettings::clipboard_retention_days` ([`CLIP_RETENTION`]).
    ClipRetention,
    /// `FridaySettings::clipboard_default_action` (C# 「既定の動作」).
    ClipDefaultAction,
    /// `FridaySettings::clipboard_max_items` ([`CLIP_MAX_ITEMS`]).
    ClipMaxItems,
    /// Excluded apps and window titles with delete buttons and an add field (whole rows).
    ClipExclusions,
    /// Fallback destinations with on/off switches and up/down buttons (whole rows).
    FallbackList,
    /// Settings › アプリ: filter, then each app with a show switch and aliases (whole rows).
    AppList,
    /// Settings › アプリ 「再読み込み」.
    ReloadApps,
    /// Settings › 共有定義: the file list with delete buttons, a path field and 「参照…」.
    SharedFiles,
    /// Settings › 共有定義: what was read, skipped entries and 「再読み込み」 (whole rows).
    SharedStatus,
    /// `FridaySettings::browser`: Windows' default or a registered browser.
    Browser,
    /// 「履歴をクリア」 (`clear_clipboard_history`).
    ClearClipboard,
    /// `FridaySettings::web_search_engine` ([`SEARCH_ENGINES`]).
    SearchEngine,
    /// Export category switches and 「書き出す…」 (whole rows).
    ExportBackup,
    /// About 「設定ファイル」 → 開く (`open_data_folder`).
    OpenDataFolder,
    /// Settings › 情報 「ログ」 (`open_log_file`).
    OpenLog,
    /// Settings › 情報 「アンインストール…」 with its inline confirmation (whole rows).
    Uninstall,
    NotesFolder,
    NotesInbox,
    /// 「パレット位置をリセット」 (`FridayBackend::reset_palette_positions`).
    ResetPalettePositions,
    /// 一般 「更新を自動で確認する」: `FridaySettings::update_check_automatically`, disabled
    /// while updating is unavailable (C# `UpdateToggle.IsEnabled = enabled`).
    AutoUpdate,
    /// 情報 「バージョン x.y.z」 row: status line (with the busy loader) and the
    /// 「更新を確認」 / 「再起動して更新」 button (C# `RefreshUpdateStatus`, ADR-0031).
    UpdateCheck,
    /// 情報 「変更履歴」 → 開く (C# `OpenChangelog`, ADR-0165).
    Changelog,
}

pub enum Control {
    /// Real `FridaySettings` boolean.
    Bool(BoolField),
    /// Mock toggle (Phase 3+ backend) keyed by id, with its default.
    Mock(&'static str, bool),
    /// Mock choice keyed by id: options and default index.
    Choice(&'static str, &'static [&'static str], usize),
    /// Read-only value.
    Value(&'static str),
    /// Mock action button (shows a HUD).
    Button(&'static str),
    Custom(Custom),
}

pub struct RowSpec {
    /// Section header inside the page ("" = the feature head without a header).
    pub section: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub control: Control,
}

const fn r(
    section: &'static str,
    title: &'static str,
    subtitle: &'static str,
    control: Control,
) -> RowSpec {
    RowSpec {
        section,
        title,
        subtitle,
        control,
    }
}

pub struct CategoryInfo {
    pub title: &'static str,
    pub glyph: &'static str,
    pub tone: TileTone,
    pub available: bool,
    pub summary: &'static str,
    /// Extra search words (other names people use for the category).
    pub aliases: &'static str,
}

pub const GROUPS: [(&str, &[SettingsCategory]); 4] = {
    use SettingsCategory::*;
    [
        ("一般", &[General, Permissions]),
        (
            "ランチャー",
            &[
                Applications,
                WindowsSettings,
                SystemActions,
                Commands,
                Quicklinks,
                Fallbacks,
            ],
        ),
        (
            "機能",
            &[
                TileLauncher,
                Clipboard,
                Snippets,
                FileSearch,
                WindowManagement,
                Navigation,
                Notes,
                Calculator,
                Ai,
                Extensions,
            ],
        ),
        ("詳細", &[SharedDefinitions, Backup, About]),
    ]
};

pub fn group_of(cat: SettingsCategory) -> &'static str {
    GROUPS
        .iter()
        .find(|(_, cats)| cats.contains(&cat))
        .map(|(g, _)| *g)
        .unwrap_or("")
}

pub fn info(cat: SettingsCategory) -> CategoryInfo {
    use SettingsCategory::*;
    let (title, glyph, tone, available, summary, aliases) = match cat {
        General => (
            "一般",
            glyphs::OPTIONS,
            TileTone::Slate,
            true,
            "ランチャーのショートカット、起動と更新、Esc キーの動作、テーマと配色。",
            "基本 general テーマ 外観 背景 マテリアル アクリル acrylic ぼかし 不透明",
        ),
        Permissions => (
            "権限",
            glyphs::PERMISSION,
            TileTone::Purple,
            false,
            "Extension ごとに、クリップボードやファイルなどへのアクセスを許可します。Extension は既定で無効で、有効にするときに確認します。",
            "permissions",
        ),
        Applications => (
            "アプリ",
            glyphs::APPLICATION,
            TileTone::Blue,
            true,
            "ランチャーで検索できるアプリの一覧。非表示や別名を設定します。",
            "applications アプリケーション",
        ),
        WindowsSettings => (
            "Windows 設定",
            glyphs::SETTINGS,
            TileTone::Slate,
            true,
            "Bluetooth やディスプレイなど、Windows の設定ページをランチャーから開きます。",
            "windows settings",
        ),
        SystemActions => (
            "システム操作",
            glyphs::SYSTEM_ACTION,
            TileTone::Red,
            true,
            "ロック、スリープ、サインアウト、再起動、シャットダウン、ごみ箱をランチャーから実行します。",
            "システムアクション system actions",
        ),
        Commands => (
            "Commands",
            glyphs::COMMAND,
            TileTone::Ink,
            true,
            "アプリを引数や作業フォルダ付きで登録し、ランチャーから実行します。",
            "コマンド commands",
        ),
        Quicklinks => (
            "Quicklinks",
            glyphs::QUICKLINK,
            TileTone::Teal,
            true,
            "ファイル、フォルダ、URL に名前を付けて、ランチャーから開きます。",
            "クイックリンク quicklinks",
        ),
        Fallbacks => (
            "検索アクション",
            glyphs::FALLBACK,
            TileTone::Orange,
            true,
            "検索結果の下に出す、Web 検索などの行き先。項目と順序、検索エンジン、ブラウザを設定します。",
            "フォールバック fallbacks",
        ),
        TileLauncher => (
            "タイルランチャー",
            glyphs::APPLICATION,
            TileTone::Blue,
            true,
            "アプリ・ファイル・フォルダ・Web サイトを決まったマスに登録して開きます。",
            "tile launcher タイル",
        ),
        Clipboard => (
            "クリップボード履歴",
            glyphs::CLIPBOARD,
            TileTone::Orange,
            true,
            "コピーしたテキストや画像の履歴。保存期間、除外するアプリなどを設定します。",
            "clipboard",
        ),
        Snippets => (
            "スニペット",
            glyphs::SNIPPET,
            TileTone::Green,
            true,
            "定型文を登録して挿入します。日付などの差し込みやキーワード展開に対応します。",
            "snippets 定型文",
        ),
        FileSearch => (
            "ファイル検索",
            glyphs::FILE_SEARCH,
            TileTone::Blue,
            true,
            "インデックス、ファイル検索のショートカット、検索するフォルダ。",
            "file search",
        ),
        WindowManagement => (
            "ウィンドウ管理",
            glyphs::WINDOW_MGMT,
            TileTone::Blue,
            true,
            "ウィンドウを画面の半分や中央などに配置します。間隔、繰り返し、ショートカットを設定します。",
            "window management 配置",
        ),
        Navigation => (
            "ナビゲーション",
            glyphs::NAVIGATION,
            TileTone::Teal,
            true,
            "開いているウィンドウをサムネイルで見ながら切り替えます。",
            "navigation ウィンドウ切り替え スイッチャー",
        ),
        Notes => (
            "Notes",
            glyphs::NOTE,
            TileTone::Amber,
            true,
            "Markdown 形式のノートとタスク。保存先のフォルダ、表示、ショートカットを設定します。",
            "ノート メモ notes",
        ),
        Calculator => (
            "計算機",
            glyphs::CALCULATOR,
            TileTone::Ink,
            true,
            "単位換算と、計算結果の桁区切り。",
            "電卓 calculator",
        ),
        Ai => (
            "AI",
            glyphs::AI,
            TileTone::Purple,
            true,
            "AI の有効化、Claude・Codex・この PC の Ollama の状態とモデル、既定のモデル、AI Actions のショートカット。",
            "ai claude chatgpt ollama",
        ),
        Extensions => (
            "Extension",
            glyphs::EXTENSION,
            TileTone::Green,
            false,
            "社内で配布された Extension をインストールして使用します。アクセスの許可は「権限」で設定します。",
            "拡張 extensions",
        ),
        SharedDefinitions => (
            "共有定義",
            glyphs::SHARED,
            TileTone::Teal,
            true,
            "共有フォルダの定義ファイルから、Commands とスニペットを読み込みます。",
            "shared definitions",
        ),
        Backup => (
            "バックアップ",
            glyphs::BACKUP,
            TileTone::Green,
            true,
            "設定、Quicklinks、Commands、スニペット、ノートを 1 つのファイルに書き出し、別の PC で読み込みます。",
            "backup 書き出し 読み込み",
        ),
        About => (
            "情報",
            glyphs::INFO,
            TileTone::Slate,
            true,
            "バージョン、更新の確認、変更履歴、設定ファイルとログの場所、アンインストール。",
            "about バージョン version",
        ),
    };
    CategoryInfo {
        title,
        glyph,
        tone,
        available,
        summary,
        aliases,
    }
}

pub fn rows(cat: SettingsCategory) -> &'static [RowSpec] {
    use Control::*;
    use SettingsCategory as C;
    match cat {
        C::General => &GENERAL,
        C::Permissions | C::Extensions => &[],
        C::Applications => {
            const {
                &[
                    r(
                        "",
                        "アプリを再読み込み",
                        "スタートメニュー、デスクトップ、Microsoft Store のアプリを探し直します。",
                        Control::Custom(self::Custom::ReloadApps),
                    ),
                    r(
                        "一覧",
                        "アプリの一覧",
                        "",
                        Control::Custom(self::Custom::AppList),
                    ),
                ]
            }
        }
        C::WindowsSettings => {
            const {
                &[r(
                    "",
                    "Windows 設定を有効にする",
                    "Bluetooth やディスプレイなどの設定ページを検索に出します。",
                    Bool(field!(windows_settings_enabled)),
                )]
            }
        }
        C::SystemActions => {
            const {
                &[
                    r(
                        "",
                        "システム操作を有効にする",
                        "ロック、スリープ、再起動などを検索に出します。",
                        Bool(field!(system_actions_enabled)),
                    ),
                    r(
                        "確認",
                        "実行前に確認する",
                        "サインアウト・再起動・シャットダウンの前に確認します。",
                        Bool(field!(system_actions_confirm)),
                    ),
                ]
            }
        }
        C::Commands => {
            const {
                &[
                    r(
                        "登録済み",
                        "登録済みの Commands",
                        "",
                        Control::Custom(self::Custom::CommandList),
                    ),
                    r(
                        "登録済み",
                        "Command を追加…",
                        "",
                        Control::Custom(self::Custom::AddCommand),
                    ),
                ]
            }
        }
        C::Quicklinks => {
            const {
                &[
                    r(
                        "登録済み",
                        "登録済みの Quicklinks",
                        "",
                        Control::Custom(self::Custom::QuicklinkList),
                    ),
                    r(
                        "登録済み",
                        "Quicklink を追加…",
                        "",
                        Control::Custom(self::Custom::AddQuicklink),
                    ),
                ]
            }
        }
        C::Fallbacks => {
            const {
                &[
                    r(
                        "項目と順序",
                        "検索アクションの一覧",
                        "",
                        Control::Custom(self::Custom::FallbackList),
                    ),
                    r(
                        "Web 検索",
                        "検索エンジン",
                        "",
                        Control::Custom(self::Custom::SearchEngine),
                    ),
                    r(
                        "Web 検索",
                        "ブラウザ",
                        "",
                        Control::Custom(self::Custom::Browser),
                    ),
                ]
            }
        }
        C::TileLauncher => {
            const {
                &[
                    r(
                        "",
                        "タイルランチャーを有効にする",
                        "決まったマスにアプリやファイルを登録して開きます。",
                        Bool(field!(tile_launcher_enabled)),
                    ),
                    r(
                        "開き方",
                        "Ctrl を 2 回押して開く",
                        "",
                        Bool(field!(tile_double_ctrl)),
                    ),
                    r(
                        "開き方",
                        "デスクトップの空き領域をダブルクリックで表示",
                        "グローバルフックを使わない安全な Raw Input で検出",
                        Bool(field!(tile_desktop_double_click)),
                    ),
                    r(
                        "開き方",
                        "カーソル位置を中心に開く",
                        "",
                        Bool(field!(tile_open_at_cursor)),
                    ),
                    r(
                        "開き方",
                        "マウスが窓から出たら隠す",
                        "画鋲で留めると隠れなくなります。",
                        Bool(field!(tile_auto_hide)),
                    ),
                    r(
                        "開き方",
                        "タイルランチャーを開く",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Tiles)),
                    ),
                ]
            }
        }
        C::Clipboard => {
            const {
                &[
                    r(
                        "",
                        "クリップボード履歴を有効にする",
                        "コピーしたテキストや画像を記録します。",
                        Bool(field!(clipboard_enabled)),
                    ),
                    r(
                        "",
                        "既定の動作",
                        "Enter で行う動作です。貼り付けは、この動作が空けたキーへ移ります。",
                        Control::Custom(self::Custom::ClipDefaultAction),
                    ),
                    r(
                        "ショートカット",
                        "クリップボード履歴を開く",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Clipboard)),
                    ),
                    r(
                        "保存",
                        "保存期間",
                        "",
                        Control::Custom(self::Custom::ClipRetention),
                    ),
                    r(
                        "保存",
                        "最大件数",
                        "ピン留め以外が超えた分は、古いものから消します。",
                        Control::Custom(self::Custom::ClipMaxItems),
                    ),
                    r(
                        "保存",
                        "履歴をクリア",
                        "ピン留めした項目は残ります。",
                        Control::Custom(self::Custom::ClearClipboard),
                    ),
                    r(
                        "除外",
                        "パスワード管理アプリを除外する",
                        "KeePass・1Password などのコピーを記録しません。",
                        Bool(field!(clipboard_exclude_passwords)),
                    ),
                    r(
                        "除外",
                        "除外するアプリとウィンドウ",
                        "",
                        Control::Custom(self::Custom::ClipExclusions),
                    ),
                ]
            }
        }
        C::Snippets => {
            const {
                &[
                    r(
                        "",
                        "スニペットを有効にする",
                        "定型文を登録して挿入します。",
                        Bool(field!(snippets_enabled)),
                    ),
                    r(
                        "",
                        "ランチャーに表示",
                        "",
                        Bool(field!(snippets_show_in_launcher)),
                    ),
                    r(
                        "ショートカット",
                        "スニペットを開く",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Snippets)),
                    ),
                    r(
                        "展開",
                        "キーワードで展開する",
                        "どのアプリでも、入力中のキーワードを定型文に置き換えます。",
                        Bool(field!(snippets_global_expand)),
                    ),
                    r(
                        "ライブラリ",
                        "登録済みのスニペット",
                        "",
                        Control::Custom(self::Custom::SnippetList),
                    ),
                    r(
                        "ライブラリ",
                        "スニペットを追加…",
                        "",
                        Control::Custom(self::Custom::AddSnippet),
                    ),
                ]
            }
        }
        C::FileSearch => {
            const {
                &[
                    r(
                        "ショートカット",
                        "ファイル検索を開く",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::FileSearch)),
                    ),
                    r(
                        "インデックス",
                        "インデックスの状態",
                        "",
                        Control::Custom(self::Custom::IndexStatus),
                    ),
                    r(
                        "インデックス",
                        "今すぐ再走査する",
                        "",
                        Control::Custom(self::Custom::Rescan),
                    ),
                    r(
                        "検索するフォルダ",
                        "登録済みのフォルダ",
                        "",
                        Control::Custom(self::Custom::Folders),
                    ),
                    r(
                        "検索するフォルダ",
                        "フォルダを追加…",
                        "",
                        Control::Custom(self::Custom::AddFolder),
                    ),
                ]
            }
        }
        C::WindowManagement => {
            const {
                &[
                    r(
                        "",
                        "ウィンドウ管理を有効にする",
                        "アクティブなウィンドウを、画面の半分や中央などに配置します。",
                        Bool(field!(window_management_enabled)),
                    ),
                    r(
                        "",
                        "ランチャーに表示",
                        "",
                        Bool(field!(window_management_show_in_launcher)),
                    ),
                    r(
                        "オプション",
                        "順次切り替え",
                        "",
                        Control::Custom(self::Custom::CycleMode),
                    ),
                    r(
                        "オプション",
                        "ウィンドウの間隔",
                        "ウィンドウ同士と、画面の端との間隔です（0〜32）。",
                        Control::Custom(self::Custom::WindowGap),
                    ),
                ]
            }
        }
        C::Navigation => {
            const {
                &[
                    r(
                        "",
                        "ナビゲーションを有効にする",
                        "開いているウィンドウをサムネイルで見ながら切り替えます。",
                        Bool(field!(navigation_enabled)),
                    ),
                    r(
                        "ショートカット",
                        "ウィンドウを切り替える",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Switcher)),
                    ),
                    r(
                        "ショートカット",
                        "同じアプリのウィンドウを切り替える",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::SwitcherApp)),
                    ),
                ]
            }
        }
        C::Notes => {
            const {
                &[
                    r(
                        "",
                        "Notes を有効にする",
                        "Markdown 形式のノートとタスクを使います。",
                        Bool(field!(notes_enabled)),
                    ),
                    r(
                        "保存先",
                        "ノートのフォルダ",
                        "",
                        Control::Custom(self::Custom::NotesFolder),
                    ),
                    r(
                        "表示",
                        "Markdown を整形して表示する",
                        "",
                        Bool(field!(notes_render_markdown)),
                    ),
                    r(
                        "表示",
                        "書式バーを表示する",
                        "",
                        Bool(field!(notes_show_formatting_bar)),
                    ),
                    r(
                        "タスク",
                        "タスクの追加先",
                        "",
                        Control::Custom(self::Custom::NotesInbox),
                    ),
                    r(
                        "ショートカット",
                        "ノートを開く",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Notes)),
                    ),
                    r(
                        "ショートカット",
                        "新しいノート",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::NoteCreate)),
                    ),
                    r(
                        "ショートカット",
                        "ノートを検索",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::NoteSearch)),
                    ),
                    r(
                        "ショートカット",
                        "タスクを見る",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Tasks)),
                    ),
                ]
            }
        }
        C::Calculator => {
            const {
                &[
                    r(
                        "計算",
                        "単位換算を使う",
                        "「10 km to mi」のように単位を換算します。",
                        Bool(field!(calculator_units)),
                    ),
                    r(
                        "計算",
                        "答えに桁区切りを付ける",
                        "",
                        Bool(field!(calculator_grouping)),
                    ),
                ]
            }
        }
        C::Ai => {
            const {
                &[
                    r(
                        "",
                        "AI を有効にする",
                        "ランチャーから AI に質問します。",
                        Bool(field!(ai_enabled)),
                    ),
                    r(
                        "",
                        "メインパレットに「AI に聞く」を表示する",
                        "入力した文字をそのまま AI に渡すボタンと Tab キーを使えるようにします。",
                        Bool(field!(ai_quick_ask_tab)),
                    ),
                    r(
                        "モデル",
                        "既定のモデル",
                        "",
                        Control::Custom(self::Custom::AiModel),
                    ),
                    r(
                        "AI Actions",
                        "AI Actions のショートカット",
                        "",
                        Control::Custom(self::Custom::Hotkey(HotkeyTarget::Ai)),
                    ),
                ]
            }
        }
        C::SharedDefinitions => {
            const {
                &[
                    r(
                        "",
                        "共有定義を有効にする",
                        "共有フォルダの定義ファイルから、Commands とスニペットを読み込みます。",
                        Bool(field!(shared_definitions_enabled)),
                    ),
                    r(
                        "定義ファイル",
                        "定義ファイルの一覧",
                        "",
                        Control::Custom(self::Custom::SharedFiles),
                    ),
                    r(
                        "定義ファイル",
                        "読み込んだ内容",
                        "",
                        Control::Custom(self::Custom::SharedStatus),
                    ),
                ]
            }
        }
        C::Backup => {
            const {
                &[
                    r(
                        "書き出し",
                        "書き出す内容",
                        "",
                        Control::Custom(self::Custom::ExportBackup),
                    ),
                    r(
                        "読み込み",
                        "ファイルから読み込む",
                        "",
                        Control::Custom(self::Custom::ImportBackup),
                    ),
                ]
            }
        }
        C::About => &ABOUT,
    }
}

static GENERAL: [RowSpec; 15] = [
    r(
        "ショートカット",
        "ランチャーを開く",
        "",
        Control::Custom(Custom::Hotkey(HotkeyTarget::Palette)),
    ),
    // C# SettingsWindow.xaml:261-300: the 「一般」 card — 「サインイン時に開く」, then the automatic
    // update check (the manual check lives in 「情報」), then 「最初の画面に戻す」.
    r(
        "一般",
        "サインイン時に開く",
        "",
        Control::Bool(field!(start_with_windows)),
    ),
    r(
        "一般",
        "更新を自動で確認する",
        "オフにしても、「情報」から手動で確認できます。",
        Control::Custom(Custom::AutoUpdate),
    ),
    r(
        "一般",
        "最初の画面に戻す",
        "ランチャーを閉じてからの時間です。",
        Control::Custom(Custom::PopToRoot),
    ),
    r(
        "外観",
        "ウィンドウモード",
        "コンパクトは入力するまで検索欄だけを表示します。",
        Control::Custom(Custom::WindowMode),
    ),
    r(
        "外観",
        "インターフェイスの大きさ",
        "パレットの文字と行の大きさ",
        Control::Custom(Custom::InterfaceSize),
    ),
    r("外観", "テーマ", "", Control::Custom(Custom::Theme)),
    r(
        "外観",
        "配色",
        "ライトとダークのそれぞれで選べます。",
        Control::Custom(Custom::Palettes),
    ),
    r(
        "外観",
        "パレットをドラッグで移動する",
        "",
        Control::Bool(field!(palette_draggable)),
    ),
    r(
        "外観",
        "パレット位置をリセット",
        "ドラッグで動かした位置を既定（画面中央の上寄り）に戻します。",
        Control::Custom(Custom::ResetPalettePositions),
    ),
    r(
        "外観",
        "動きを減らす",
        "",
        Control::Bool(field!(reduced_motion)),
    ),
    r(
        "背景マテリアル",
        "背景スタイル",
        "アクリルは背面をぼかして透かします。",
        Control::Custom(Custom::SurfaceMaterial),
    ),
    r(
        "背景マテリアル",
        "アクリルの濃さ",
        "高いほど文字が読みやすくなります。",
        Control::Custom(Custom::Acrylic(AcrylicParam::Opacity)),
    ),
    r(
        "背景マテリアル",
        "輝度バランス",
        "背面の明るさの残し方",
        Control::Custom(Custom::Acrylic(AcrylicParam::Luminosity)),
    ),
    r(
        "Esc キー",
        "Esc キーの動作",
        "検索欄が空のときの動作です。",
        Control::Custom(Custom::EscapeKeyBehavior),
    ),
];

static ABOUT: [RowSpec; 5] = [
    // Title shows 「バージョン {current_version}」 and the subtitle the live update status
    // (C# `VersionText` + `UpdateStatusText`).
    r(
        "Friday",
        "バージョン",
        "",
        Control::Custom(Custom::UpdateCheck),
    ),
    r(
        "Friday",
        "変更履歴",
        "配った版ごとの変更点を、ブラウザーで開きます。",
        Control::Custom(Custom::Changelog),
    ),
    // C# SettingsWindow.xaml:1672-1757: one 「Friday」 card — no framework / font rows, and
    // 設定ファイル shows its path under the label. (はじめての案内 is held, DEC-0026.)
    r(
        "Friday",
        "設定ファイル",
        "%APPDATA%\\Friday\\settings.json",
        Control::Custom(Custom::OpenDataFolder),
    ),
    r(
        "Friday",
        "ログ",
        "%LOCALAPPDATA%\\Friday\\friday.log",
        Control::Custom(Custom::OpenLog),
    ),
    r(
        "Friday",
        "アンインストール",
        "Friday を終了し、この PC から削除します。",
        Control::Custom(Custom::Uninstall),
    ),
];

/// Seconds options for 「最初の画面に戻す」 and their values.
pub const POP_TO_ROOT: [(&str, u32); 6] = [
    ("すぐに", 0),
    ("5 秒後", 5),
    ("15 秒後", 15),
    ("30 秒後", 30),
    ("60 秒後", 60),
    ("90 秒後", 90),
];

/// 「保存期間」 options and their `clipboard_retention_days` (0 = 無期限).
/// 「最大件数」 choices (C# `ClipboardMaxItemsChoices`; the file accepts 100 to 10,000, 1,000 by default).
pub const CLIP_MAX_ITEMS: [u32; 4] = [100, 500, 1000, 5000];

/// Index of the [`CLIP_MAX_ITEMS`] choice nearest to `value` (C# `NearestMaxItems`).
pub fn nearest_clip_max_items(value: u32) -> usize {
    CLIP_MAX_ITEMS
        .iter()
        .enumerate()
        .min_by_key(|(_, choice)| choice.abs_diff(value))
        .map_or(0, |(i, _)| i)
}

pub const CLIP_RETENTION: [(&str, u32); 5] = [
    ("1 日", 1),
    ("7 日", 7),
    ("30 日", 30),
    ("90 日", 90),
    ("無期限", 0),
];

/// 「検索エンジン」 options: the C# `SearchEngine` name stored in `web_search_engine`, and its label
/// (audit M26: C# cannot read any other name). `Custom` is shown when set, but the cycle skips it:
/// its URL is edited in settings.json.
pub const SEARCH_ENGINES: [(&str, &str); 4] = [
    ("Google", "Google"),
    ("Bing", "Bing"),
    ("DuckDuckGo", "DuckDuckGo"),
    ("YahooJapan", "Yahoo! JAPAN"),
];

// ── Search ──────────────────────────────────────────────────────────────────

/// Case / width / kana folding (大小・全角半角・かな を区別しない — ADR-0147).
pub fn normalize(s: &str) -> String {
    s.chars()
        .map(|c| {
            let u = c as u32;
            let c = match u {
                0xFF01..=0xFF5E => char::from_u32(u - 0xFEE0).unwrap_or(c),
                0x3000 => ' ',
                0x30A1..=0x30F6 => char::from_u32(u - 0x60).unwrap_or(c),
                _ => c,
            };
            c.to_lowercase().next().unwrap_or(c)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum SearchHit {
    Category(SettingsCategory),
    Row {
        cat: SettingsCategory,
        title: &'static str,
        section: &'static str,
    },
}

/// Categories first (title / aliases, then summary), then rows: title hits → section/category hits →
/// subtitle hits, at most 30 (DESIGN §7).
pub fn search(query: &str) -> Vec<SearchHit> {
    let q = normalize(query);
    let terms: Vec<&str> = q.split_whitespace().collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let all = |hay: &str| terms.iter().all(|t| hay.contains(t));
    // Categories: title / alias hits rank above summary-only hits (「クリップ」 → クリップボード履歴 before 権限).
    let mut out = Vec::new();
    let mut by_summary = Vec::new();
    for cat in SettingsCategory::ALL {
        let i = info(cat);
        // C# `SettingsCatalog.Filter`: a group name hit (「機能」) lists that whole group.
        if all(&normalize(group_of(cat))) || all(&normalize(&format!("{} {}", i.title, i.aliases)))
        {
            out.push(SearchHit::Category(cat));
        } else if all(&normalize(i.summary)) {
            by_summary.push(SearchHit::Category(cat));
        }
    }
    out.append(&mut by_summary);
    let mut tiers: [Vec<SearchHit>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for cat in SettingsCategory::ALL {
        let i = info(cat);
        for row in rows(cat) {
            let hit = SearchHit::Row {
                cat,
                title: row.title,
                section: row.section,
            };
            let title = normalize(row.title);
            let ctx = normalize(&format!(
                "{} {} {} {}",
                row.title, row.section, i.title, i.aliases
            ));
            let full = normalize(&format!("{ctx} {}", row.subtitle));
            if all(&title) {
                tiers[0].push(hit);
            } else if all(&ctx) {
                tiers[1].push(hit);
            } else if all(&full) {
                tiers[2].push(hit);
            }
        }
    }
    out.extend(tiers.into_iter().flatten());
    out.truncate(30);
    out
}
