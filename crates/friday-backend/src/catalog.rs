//! Native Windows Start Menu discovery, Built-in Friday features, Windows Settings (`ms-settings:`),
//! System Actions, and Window Management command catalog.

use std::collections::HashSet;
use std::env;
use std::path::PathBuf;

use friday_core::models::{
    ArgumentSpec, FridayWindowKind, IconHint, ItemId, ItemKind, PaletteMode, SearchItem, TileTone,
};

/// Discovered desktop application from Windows Start Menu folders.
#[derive(Clone, Debug)]
pub struct DiscoveredApp {
    pub id: String,
    pub name: String,
    pub path: String,
    pub aliases: Vec<String>,
}

/// Scans the Start Menu Programs folders (Current User first, then All Users, like C#
/// `StartMenuAppProvider.DefaultRoots`) and the user's Desktop for `.lnk` / `.url` /
/// `.appref-ms` shortcuts. The Desktop is read one level deep only: it often holds large folders
/// that would slow every catalog rebuild.
pub fn discover_start_menu_apps() -> Vec<DiscoveredApp> {
    let mut roots: Vec<(PathBuf, usize)> = Vec::new();
    for base in ["APPDATA", "ProgramData"] {
        if let Some(dir) = env::var_os(base) {
            roots.push((
                PathBuf::from(dir)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
                5,
            ));
        }
    }
    if let Some(desktop) = crate::win32::desktop_directory() {
        roots.push((desktop, 1));
    }

    let mut seen_names = HashSet::new();
    let mut apps = Vec::new();

    for (root, depth) in roots {
        if !root.exists() {
            continue;
        }
        for entry in jwalk::WalkDir::new(&root)
            .max_depth(depth)
            .skip_hidden(true)
            .into_iter()
            .flatten()
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !["lnk", "url", "appref-ms"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
            {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let trimmed = stem.trim();
            if trimmed.is_empty() || is_noise_shortcut(trimmed) {
                continue;
            }
            if ext.eq_ignore_ascii_case("lnk") && is_missing_fixed_drive_target(&path) {
                continue;
            }
            let key = trimmed.to_lowercase();
            if !seen_names.insert(key) {
                continue;
            }
            let full = path.to_string_lossy().into_owned();
            apps.push(DiscoveredApp {
                id: format!("app:{full}"),
                name: trimmed.to_owned(),
                path: full,
                aliases: app_aliases(trimmed),
            });
        }
    }

    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Returns `true` only when `link` resolves to a local fixed-drive path that Windows explicitly
/// reports as missing (`ERROR_FILE_NOT_FOUND` / `ERROR_PATH_NOT_FOUND`). Removable/network drives,
/// access-denied targets, and virtual/UWP shortcuts are conservatively kept.
/// Design inspired by LingCore/WinShun (`AppCatalog::appTargetGone`, MIT License).
fn is_missing_fixed_drive_target(link: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const DRIVE_FIXED: u32 = 3;
        const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
        const ERROR_FILE_NOT_FOUND: u32 = 2;
        const ERROR_PATH_NOT_FOUND: u32 = 3;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
            fn GetFileAttributesW(path: *const u16) -> u32;
            fn GetLastError() -> u32;
        }

        let Some(target) = crate::setup::read_shortcut_target(link) else {
            return false;
        };
        let raw = target.to_string_lossy();
        let bytes = raw.as_bytes();
        if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
            return false;
        }
        let drive = [u16::from(bytes[0]), b':' as u16, b'\\' as u16, 0];
        // SAFETY: `drive` is a NUL-terminated UTF-16 drive root (`X:\`).
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
            return false;
        }
        let wide: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 path.
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs != INVALID_FILE_ATTRIBUTES {
            return false;
        }
        // SAFETY: Reads the thread-local error code from the failed `GetFileAttributesW` above.
        let err = unsafe { GetLastError() };
        matches!(err, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
    }
    #[cfg(not(windows))]
    {
        let _ = link;
        false
    }
}

fn is_noise_shortcut(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("uninstall")
        || lower.contains("アンインストール")
        || lower.contains("readme")
        || lower.contains("help")
        || lower.contains("manual")
        || lower.contains("license")
        || lower.contains("website")
        || lower.starts_with("visit ")
}

pub(crate) fn app_aliases(name: &str) -> Vec<String> {
    let lower = name.to_ascii_lowercase();
    let mut out = Vec::new();
    if lower.contains("visual studio code") {
        out.extend(["vscode".to_owned(), "code".to_owned()]);
    } else if lower.contains("windows terminal") || lower == "terminal" {
        out.extend(["wt".to_owned(), "term".to_owned(), "ターミナル".to_owned()]);
    } else if lower.contains("notepad") || name.contains("メモ帳") {
        out.extend(["notepad".to_owned(), "メモ帳".to_owned()]);
    } else if lower.contains("google chrome") {
        out.extend(["chrome".to_owned(), "browser".to_owned()]);
    } else if lower.contains("microsoft edge") {
        out.extend(["edge".to_owned(), "browser".to_owned()]);
    } else if lower.contains("powershell") {
        out.extend(["pwsh".to_owned(), "ps".to_owned()]);
    } else if lower.contains("command prompt") || name.contains("コマンド プロンプト") {
        out.extend(["cmd".to_owned(), "コマンド".to_owned()]);
    }
    out
}

/// Built-in Friday features exposed in Launcher.
pub fn builtin_features() -> Vec<(SearchItem, Vec<String>)> {
    vec![
        (
            SearchItem {
                id: ItemId::from("friday:file-search"),
                kind: ItemKind::BuiltinFeature,
                title: "ファイルを検索".to_owned(),
                location: None,
                target_path: "friday://files".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F3AF}',
                    tone: Some(TileTone::Teal),
                },
                pinned: false,
                primary_action_label: "ファイル検索を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::FileSearch),
                opens_window: None,
            },
            vec![
                "files".to_owned(),
                "file search".to_owned(),
                "ファイル検索".to_owned(),
            ],
        ),
        (
            SearchItem {
                id: ItemId::from("friday:clipboard-history"),
                kind: ItemKind::BuiltinFeature,
                title: "クリップボード履歴".to_owned(),
                location: None,
                target_path: "friday://clipboard".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F2CA}',
                    tone: Some(TileTone::Orange),
                },
                pinned: false,
                primary_action_label: "クリップボード履歴を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Clipboard),
                opens_window: None,
            },
            vec!["clipboard".to_owned(), "clip".to_owned(), "履歴".to_owned()],
        ),
        (
            SearchItem {
                id: ItemId::from("friday:snippets"),
                kind: ItemKind::BuiltinFeature,
                title: "スニペットを検索".to_owned(),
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
            vec!["snippets".to_owned(), "定型文".to_owned()],
        ),
        (
            SearchItem {
                id: ItemId::from("friday:notes"),
                kind: ItemKind::BuiltinFeature,
                title: "ノートを開く".to_owned(),
                location: None,
                target_path: "friday://notes".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F56C}',
                    tone: Some(TileTone::Amber),
                },
                pinned: false,
                primary_action_label: "ノートを開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: Some(FridayWindowKind::Notes),
            },
            vec!["notes".to_owned(), "ノート".to_owned(), "メモ".to_owned()],
        ),
        (
            SearchItem {
                id: ItemId::from("friday:tasks"),
                kind: ItemKind::BuiltinFeature,
                title: "タスクを見る".to_owned(),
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
            vec!["tasks".to_owned(), "todo".to_owned(), "タスク".to_owned()],
        ),
        (
            SearchItem {
                id: ItemId::from(friday_core::window_switch::COMMAND_ID),
                kind: ItemKind::Command,
                title: "ウィンドウを切り替える".to_owned(),
                location: None,
                target_path: "friday://switcher".to_owned(),
                section: "Commands".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F18E}',
                    tone: Some(TileTone::Teal),
                },
                pinned: false,
                primary_action_label: "Command を実行".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: Some(FridayWindowKind::WindowSwitcher),
            },
            vec![
                "switch".to_owned(),
                "window switcher".to_owned(),
                "ウィンドウ切り替え".to_owned(),
            ],
        ),
        (
            SearchItem {
                id: ItemId::from("friday:settings"),
                kind: ItemKind::BuiltinFeature,
                title: "Friday 設定".to_owned(),
                location: None,
                target_path: "friday://settings".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F6AA}',
                    tone: Some(TileTone::Slate),
                },
                pinned: false,
                primary_action_label: "設定を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: Some(FridayWindowKind::Settings),
            },
            vec![
                "settings".to_owned(),
                "preferences".to_owned(),
                "設定".to_owned(),
            ],
        ),
        (
            SearchItem {
                id: ItemId::from("friday:ai"),
                kind: ItemKind::BuiltinFeature,
                title: "AI に聞く".to_owned(),
                location: None,
                target_path: "friday://ai".to_owned(),
                section: "よく使う項目".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F708}',
                    tone: Some(TileTone::Purple),
                },
                pinned: false,
                primary_action_label: "AI を開く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Ai),
                opens_window: None,
            },
            vec!["ai".to_owned(), "ask".to_owned()],
        ),
    ]
}

/// Real Windows Settings (`ms-settings:*`) catalog.
pub fn windows_settings_catalog() -> Vec<(SearchItem, Vec<String>)> {
    // C# `WindowsSettingsCatalog.Pages` (ADR-0070): key, title, aliases.
    const PAGES: &[(&str, &str, &str)] = &[
        (
            "display",
            "ディスプレイ",
            "display, screen, monitor, 画面, 明るさ, 画面の明るさ, 拡大, ディスプレイの拡大, 解像度",
        ),
        (
            "sound",
            "サウンド",
            "sound, audio, volume, 音量, 音, スピーカー, マイク",
        ),
        ("apps-volume", "音量ミキサー", "volume mixer, アプリの音量"),
        ("notifications", "通知", "notifications, 通知の設定"),
        (
            "powersleep",
            "電源",
            "power, sleep, battery, スリープ, バッテリー, 電源とバッテリー",
        ),
        (
            "storagesense",
            "ストレージ",
            "storage, disk space, ディスク容量, 空き容量",
        ),
        (
            "storagepolicies",
            "ストレージ センサー",
            "storage sense, 容量の自動管理",
        ),
        (
            "clipboard",
            "クリップボード",
            "clipboard, コピー履歴, Windows のクリップボード",
        ),
        (
            "multitasking",
            "マルチタスク",
            "multitasking, snap, スナップ, 仮想デスクトップ",
        ),
        ("nightlight", "夜間モード", "night light, ブルーライト"),
        (
            "about",
            "バージョン情報",
            "about, system information, PC 情報, パソコンの情報",
        ),
        (
            "remotedesktop",
            "リモート デスクトップ",
            "remote desktop, RDP, 遠隔接続",
        ),
        ("recovery", "回復", "recovery, リセット, 復元"),
        (
            "activation",
            "ライセンス認証",
            "activation, Windows ライセンス",
        ),
        (
            "bluetooth",
            "Bluetooth とデバイス",
            "bluetooth, devices, ブルートゥース, デバイス",
        ),
        (
            "printers",
            "プリンターとスキャナー",
            "printers, scanners, 印刷, プリンタ, スキャナ",
        ),
        ("mousetouchpad", "マウス", "mouse, ポインター, マウスの速度"),
        (
            "devices-touchpad",
            "タッチパッド",
            "touchpad, トラックパッド",
        ),
        ("typing", "入力", "typing, text input, 文字入力, 入力の設定"),
        ("autoplay", "自動再生", "autoplay, メディアの自動再生"),
        ("usb", "USB", "usb, USB の設定"),
        (
            "network-status",
            "ネットワークとインターネット",
            "network, internet, ネットワーク, インターネット, 接続",
        ),
        ("network-wifi", "Wi-Fi", "wifi, wireless, 無線, 無線 LAN"),
        (
            "network-ethernet",
            "イーサネット",
            "ethernet, wired, 有線 LAN",
        ),
        ("network-vpn", "VPN", "vpn, 仮想プライベートネットワーク"),
        ("network-proxy", "プロキシ", "proxy, プロキシ サーバー"),
        (
            "network-airplanemode",
            "機内モード",
            "airplane mode, flight mode",
        ),
        (
            "network-wifisettings",
            "既知のネットワークの管理",
            "known networks, 保存済み Wi-Fi",
        ),
        (
            "defaultapps",
            "既定のアプリ",
            "default apps, 既定, デフォルトアプリ, 関連付け",
        ),
        (
            "appsfeatures",
            "インストールされているアプリ",
            "installed apps, apps and features, アプリと機能, アンインストール",
        ),
        (
            "startupapps",
            "スタートアップ",
            "startup apps, startup, 自動起動",
        ),
        (
            "optionalfeatures",
            "オプション機能",
            "optional features, 追加機能",
        ),
        (
            "appsforwebsites",
            "Web サイト用のアプリ",
            "apps for websites, ウェブサイト用のアプリ",
        ),
        (
            "personalization-background",
            "背景",
            "background, wallpaper, 壁紙, デスクトップの背景",
        ),
        (
            "personalization-colors",
            "色",
            "colors, accent, アクセントカラー, ダークモード",
        ),
        ("themes", "テーマ", "themes, theme, 外観"),
        ("lockscreen", "ロック画面", "lock screen, ロック画面の背景"),
        (
            "personalization-start",
            "スタート",
            "start menu, スタートメニュー",
        ),
        ("taskbar", "タスク バー", "taskbar, タスクバー"),
        ("fonts", "フォント", "fonts, font, 書体"),
        (
            "dateandtime",
            "日付と時刻",
            "date and time, clock, timezone, 時計, 時刻, タイムゾーン",
        ),
        (
            "regionlanguage",
            "言語と地域",
            "language and region, language, region, 言語, 地域",
        ),
        (
            "keyboard-advanced",
            "キーボードの詳細設定",
            "advanced keyboard, 入力言語, 入力方式",
        ),
        ("speech", "音声認識", "speech, speech recognition, 音声"),
        (
            "easeofaccess-keyboard",
            "キーボード",
            "keyboard, accessibility keyboard, 固定キー, フィルターキー",
        ),
        (
            "easeofaccess-mousepointer",
            "マウス ポインターとタッチ",
            "mouse pointer, touch, ポインターの色, ポインターの大きさ",
        ),
        (
            "easeofaccess-display",
            "テキストのサイズ",
            "text size, 文字のサイズ, 文字の大きさ",
        ),
        (
            "easeofaccess-magnifier",
            "拡大鏡",
            "magnifier, magnification",
        ),
        (
            "easeofaccess-colorfilter",
            "カラー フィルター",
            "color filters, 色覚",
        ),
        (
            "easeofaccess-highcontrast",
            "コントラスト テーマ",
            "contrast themes, high contrast, ハイコントラスト",
        ),
        (
            "easeofaccess-narrator",
            "ナレーター",
            "narrator, screen reader, 読み上げ",
        ),
        (
            "easeofaccess-visualeffects",
            "視覚効果",
            "visual effects, アニメーション, 透明効果",
        ),
        (
            "privacy",
            "プライバシーとセキュリティ",
            "privacy, security, プライバシー, セキュリティ",
        ),
        (
            "privacy-location",
            "位置情報",
            "location, GPS, 位置情報のアクセス許可",
        ),
        (
            "privacy-webcam",
            "カメラ",
            "camera privacy, webcam, カメラのアクセス許可",
        ),
        (
            "privacy-microphone",
            "マイク",
            "microphone privacy, マイクのアクセス許可",
        ),
        (
            "privacy-feedback",
            "診断とフィードバック",
            "diagnostics and feedback, 診断データ",
        ),
        (
            "privacy-documents",
            "ドキュメント",
            "documents privacy, ドキュメントのアクセス許可",
        ),
        (
            "privacy-pictures",
            "ピクチャ",
            "pictures privacy, 写真のアクセス許可",
        ),
        (
            "privacy-videos",
            "ビデオ",
            "videos privacy, 動画のアクセス許可",
        ),
        (
            "privacy-broadfilesystemaccess",
            "ファイル システム",
            "file system privacy, ファイルのアクセス許可",
        ),
        (
            "windowsupdate",
            "Windows Update",
            "windows update, 更新, Windows 更新",
        ),
        (
            "windowsupdate-history",
            "更新の履歴",
            "update history, 更新履歴",
        ),
        (
            "windowsupdate-options",
            "Windows Update の詳細オプション",
            "advanced update options, 更新の詳細設定",
        ),
        (
            "windowsdefender",
            "Windows セキュリティ",
            "windows security, defender, ウイルス対策",
        ),
        (
            "troubleshoot",
            "トラブルシューティング",
            "troubleshoot, troubleshooter, 問題の解決",
        ),
    ];

    PAGES
        .iter()
        .map(|(key, title, aliases)| {
            let uri = format!("ms-settings:{key}");
            (
                SearchItem {
                    id: ItemId::from(format!("friday:{uri}").as_str()),
                    kind: ItemKind::WindowsSetting,
                    title: (*title).to_owned(),
                    location: None,
                    target_path: uri,
                    section: "Windows 設定".to_owned(),
                    icon: IconHint::Glyph {
                        codepoint: '\u{F6AA}',
                        tone: Some(TileTone::Slate),
                    },
                    pinned: false,
                    primary_action_label: "Windows 設定を開く".to_owned(),
                    match_ranges: Vec::new(),
                    arguments: Vec::new(),
                    opens_mode: None,
                    opens_window: None,
                },
                aliases.split(", ").map(str::to_owned).collect(),
            )
        })
        .collect()
}

/// Friday System Actions (C# `Friday.Core.Launching.SystemActions.Entries`: same set, titles and
/// aliases). Sleep is listed only when the PC supports S1–S3 and hibernate only with a full
/// hibernation file (C# `SystemActions.IsAvailable`).
pub fn system_actions_catalog(
    can_sleep: bool,
    can_hibernate: bool,
) -> Vec<(SearchItem, Vec<String>)> {
    const ACTIONS: &[(&str, &str, char, &[&str])] = &[
        (
            "sys:lock",
            "ロック",
            '\u{F50F}',
            &["lock", "lock workstation", "画面をロック"],
        ),
        (
            "sys:sleep",
            "スリープ",
            '\u{F8A2}',
            &["sleep", "suspend", "省電力"],
        ),
        (
            "sys:hibernate",
            "休止状態",
            '\u{F8A2}',
            &["hibernate", "hibernation", "休止"],
        ),
        (
            "sys:signout",
            "サインアウト",
            '\u{F6C4}',
            &["sign out", "log off", "logout", "ログオフ"],
        ),
        (
            "sys:restart",
            "再起動",
            '\u{F182}',
            &["restart", "reboot", "リブート"],
        ),
        (
            "sys:shutdown",
            "シャットダウン",
            '\u{F62E}',
            &["shutdown", "power off", "電源を切る"],
        ),
        (
            "sys:recycle-bin",
            "ごみ箱を開く",
            '\u{F34D}',
            &["recycle bin", "trash", "ごみ箱", "ゴミ箱"],
        ),
    ];

    ACTIONS
        .iter()
        .filter(|(id, ..)| match *id {
            "sys:sleep" => can_sleep,
            "sys:hibernate" => can_hibernate,
            _ => true,
        })
        .map(|(id, title, glyph, aliases)| {
            (
                SearchItem {
                    id: ItemId::from(*id),
                    kind: ItemKind::SystemAction,
                    title: (*title).to_owned(),
                    location: None,
                    target_path: (*id).to_owned(),
                    section: "システム操作".to_owned(),
                    icon: IconHint::Glyph {
                        codepoint: *glyph,
                        tone: Some(TileTone::Red),
                    },
                    pinned: false,
                    primary_action_label: (*title).to_owned(),
                    match_ranges: Vec::new(),
                    arguments: Vec::new(),
                    opens_mode: None,
                    opens_window: None,
                },
                aliases.iter().map(|s| (*s).to_owned()).collect(),
            )
        })
        .collect()
}

/// All 33 Friday Window Management commands (exact parity with `Friday.Core.WindowManagement.WindowCommands`).
pub fn window_commands_catalog() -> Vec<(SearchItem, Vec<String>)> {
    friday_core::window_layout::ALL_WINDOW_COMMANDS
        .iter()
        .map(|cmd| {
            let mut aliases = vec![
                cmd.short_id.replace('-', " "),
                cmd.short_id.to_owned(),
                cmd.title.to_owned(),
                cmd.group.to_owned(),
                format!("ウィンドウ: {}", cmd.title),
            ];
            match cmd.short_id {
                "left-half" => aliases.extend(["snap left".to_owned(), "左".to_owned()]),
                "right-half" => aliases.extend(["snap right".to_owned(), "右".to_owned()]),
                "top-half" => aliases.extend(["snap top".to_owned(), "上".to_owned()]),
                "bottom-half" => aliases.extend(["snap bottom".to_owned(), "下".to_owned()]),
                "maximize" => aliases.push("max".to_owned()),
                "next-display" => aliases.push("monitor".to_owned()),
                "previous-display" => aliases.push("monitor".to_owned()),
                _ => {}
            }
            (
                SearchItem {
                    id: ItemId::from(cmd.id),
                    kind: ItemKind::WindowCommand,
                    title: cmd.title.to_owned(),
                    location: None,
                    target_path: cmd.short_id.to_owned(),
                    section: "Commands".to_owned(),
                    icon: IconHint::WindowLayout(cmd.short_id.to_owned()),
                    pinned: false,
                    primary_action_label: "Command を実行".to_owned(),
                    match_ranges: Vec::new(),
                    arguments: Vec::new(),
                    opens_mode: None,
                    opens_window: None,
                },
                aliases,
            )
        })
        .collect()
}

/// Parses Friday Quicklink / Snippet placeholders into typed `ArgumentSpec` values
/// (using `friday_core::template::snippet_arguments` and `quicklink_arguments`, so built-in
/// tokens like `{date}`, `{time}`, `{clipboard}`, `{uuid}`, `{cursor}` are never misclassified
/// as user-prompted arguments, and `options="..."` choices are preserved).
pub fn parse_placeholders(template: &str) -> Vec<ArgumentSpec> {
    let snippet_ref = friday_core::template::SnippetRef {
        id: "_parse".to_owned(),
        name: String::new(),
        text: template.to_owned(),
        keyword: None,
        enabled: true,
        show_confirmation: false,
        is_shared: false,
    };
    let snippet_args = friday_core::template::snippet_arguments(&snippet_ref, &[]);
    if !snippet_args.is_empty() {
        return snippet_args
            .into_iter()
            .map(|a| {
                let display = a.display_name().to_owned();
                ArgumentSpec {
                    initial_value: a.initial_value(),
                    placeholder: format!("{display} を入力"),
                    name: a.name,
                    required: a.default.is_none(),
                    choices: a.options,
                }
            })
            .collect();
    }
    let ql_args = friday_core::template::quicklink_arguments(template);
    if !ql_args.is_empty() {
        return ql_args
            .into_iter()
            .map(|a| {
                let display = a.display_name().to_owned();
                ArgumentSpec {
                    placeholder: format!("{display} を入力"),
                    name: a.name,
                    required: a.default.is_none(),
                    choices: Vec::new(),
                    initial_value: String::new(),
                }
            })
            .collect();
    }
    Vec::new()
}

/// Builds a concise icon hint for a file/folder path.
pub fn icon_for_path(path: &str, is_dir: bool) -> IconHint {
    if is_dir {
        return IconHint::Folder;
    }
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext.is_empty() {
        IconHint::FileExt("file".to_owned())
    } else {
        IconHint::FileExt(ext)
    }
}

/// Builds a monogram app badge for a discovered application.
pub fn icon_for_app(name: &str) -> IconHint {
    let mono: String = name
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let hash = name
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_add(b as usize));
    const TONES: [TileTone; 7] = [
        TileTone::Blue,
        TileTone::Teal,
        TileTone::Green,
        TileTone::Amber,
        TileTone::Orange,
        TileTone::Purple,
        TileTone::Ink,
    ];
    IconHint::AppBadge {
        monogram: if mono.is_empty() {
            "A".to_owned()
        } else {
            mono
        },
        tone: TONES[hash % TONES.len()],
    }
}

#[cfg(test)]
mod argument_tests {
    use super::parse_placeholders;

    #[test]
    fn missing_fixed_drive_shortcut_target_is_detected() {
        let dir = std::env::temp_dir().join(format!(
            "friday-catalog-lnk-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let live_link = dir.join("live.lnk");
        let dead_link = dir.join("dead.lnk");
        let exe = std::env::current_exe().unwrap();
        let missing = dir.join("definitely_removed_app_binary.exe");

        crate::setup::write_shortcut(&live_link, &exe).unwrap();
        crate::setup::write_shortcut(&dead_link, &missing).unwrap();

        assert!(!super::is_missing_fixed_drive_target(&live_link));
        assert!(super::is_missing_fixed_drive_target(&dead_link));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choice_initial_value_prefers_a_valid_default_and_falls_back_to_the_first_choice() {
        let args = parse_placeholders(
            r#"{argument name="place" options="A,B" default="B"} {argument name="time" options="AM,PM"}"#,
        );
        assert_eq!(args[0].initial_value, "B");
        assert_eq!(args[1].initial_value, "AM");
    }
}
