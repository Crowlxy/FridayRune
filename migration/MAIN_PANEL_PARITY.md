# メインパネル（MainWindow / パレット）挙動パリティ

C# 旧 Friday（`E:\friday-dev\projects\Friday\src\Friday.App\MainWindow*.cs`, `Friday.Core\Palette\*`）を正として、
Rust 版パレットの挙動差分を洗い出し、状態を記録する。範囲外: Notes、ウィンドウ切り替え/管理、タイルランチャー。

状態: **fixed** = 修正済み / **match** = 元から一致 / **intentional** = 意図的に違う（理由付き） / **open** = 未対応（理由付き） / **n/a** = 実装不能（理由付き）

経緯: Gemini 4 Neon → Claude Opus の WIP を引き継ぎ。Gemini 差分は未検証扱いで C# と突き合わせた。
2026-12-03: 各行をコードと C# で再確認し、状態を確定（根拠列は Rust 側の場所）。

## 1. ホットキー / 表示・非表示

| # | 項目 | C# | 状態 | Rust の根拠 |
|---|---|---|---|---|
| H1 | パレットのホットキー: ランチャー表示中なら（フォーカスの有無に関係なく）隠す。他の画面ならランチャーを開く | `MainWindow.xaml.cs:601-609` | fixed | `main.rs` `toggle_palette_from_hotkey` / `decide_screen_hotkey`（単体テスト） |
| H2 | モード専用ホットキーは同じモード表示中なら隠すトグル。機能オフ・登録フォルダ無しならランチャー＋エラー HUD（表示中なら HUD のみ） | `Clipboard.cs:192-209` ほか | fixed | `toggle_palette_mode_from_hotkey` / `screen_unavailable_message` |
| H3 | 機能オフのホットキーは登録しない（Clipboard/Snippets/AI/Notes） | `App.xaml.cs:642-730` | fixed | `register_configured_shortcuts`（`enabled` 判定） |
| H4 | パレットのホットキー登録失敗時は 設定 → Alt+Space → Ctrl+Alt+Space の順に試す（ランチャーを最初に登録） | `App.xaml.cs:180, 613-632` | fixed | 同上。他のホットキーと重なる代替を飛ばす独自処理は C# に無いので削除 |
| H5 | AI ホットキーは前面アプリの選択文字列を読んでから AI アクションを開く | `AiActions.cs:47-84` | open | AI Actions 機能（`BeginAiActions` / `AiActionEntry`）と選択文字の読み取り（`SnippetSelection` / UIA）が Rust に未移植。AI 通信もモック段階（FEATURE_MATRIX）。今は AI 画面を開くだけ（トグルしない点は C# と一致）。別タスクで AI Actions ごと移植する |
| H6 | 非表示時は状態を保持し、`PopToRoot` 秒（既定 30 s）後に初期化 | `xaml.cs:420-459, 561-579` | match | `apply_pop_to_root_on_show` |
| H7 | 表示のたびに再検索し、選択を先頭（クリップボードは着地行）へ | `xaml.cs:310`（`RunQueryAsync()` keepSelection: false） | fixed | `requery_on_show`（テスト `every_show_requeries_and_selects_the_top_row`。クリップボードの着地行は C# `RunQueryCoreAsync` の `ClipboardRows.Landing` と同じ）。表示中のランチャーへのトレイ/再起動は前面化のみ（C# `ShowLauncher` と同じ） |
| H8 | フォーカス喪失で即非表示（貼り付け中のみ例外） | `xaml.cs:194-205` | intentional | 表示直後 200 ms だけ喪失通知を無視する（`SHOW_FOCUS_GRACE`）。Win32 で前面化が確定する前に一時的な非アクティブ通知が届き、開いた直後に閉じてしまうため。猶予後は C# と同じく即非表示。副作用: 猶予中の本当の喪失は再確認しないので、開いた直後 200 ms 以内に他の窓へ移ると開いたまま残る（C# は隠す）|

## 2. 配置 / 形 / 高さ

| # | 項目 | C# | 状態 | Rust の根拠 |
|---|---|---|---|---|
| P1 | カーソルのあるモニター、水平中央・作業領域の 18% | `PalettePlacement.cs:52-60` | match | `palette_home` |
| P2 | 配置計算に UI サイズ（1.0/1.1/1.2）を掛ける | `InterfaceSize.cs:63-67`, `Drag.cs:193` | fixed | `main.rs` `palette_zoom` を幅・高さ・ヘッダーに適用 |
| P3 | モニターごとの位置記憶 | `Drag.cs:182-199` | match | `palette_positions` |
| P4 | ドラッグ中の中央線・既定高さへのスナップ | `Drag.cs:59-176` | fixed | `activation.rs` `WM_MOVING` サブクラス + `snap_palette` |
| P5 | 縮小（475→64）はアニメーションせず即時、展開のみばね。非表示中は常に即時 | `Shape.cs:49`, `xaml.cs:300` | fixed | `step_expansion`（目標が 64 なら即時）、`land_palette_shape`（`show_palette` で非表示からの表示時）。DEC-0006 のユーザー指示は展開のばねのみだったため C# に合わせた（DEC-0016） |
| P6 | 起動時は非表示 | `App.xaml.cs:164-166` | match | — |

## 3. キー操作

| # | 項目 | C# | 状態 | Rust の根拠 |
|---|---|---|---|---|
| K1 | Ctrl+Shift+Enter（項目）= Ctrl+Enter（場所を表示） | `Palette.cs:709` | fixed | `keys.rs` Ctrl+Enter 分岐 |
| K2 | Ctrl+Enter（フォールバック行）= Enter | `Palette.cs:1332-1334` | fixed | `state.rs` `activate`（`is_fallback`） |
| K3 | Ctrl+Enter（システム操作）は何もしない | `SystemActions.cs:20` | fixed | 同上（`sys:`） |
| K4 | Esc で検索語を消したら選択を先頭へ | text changed → 0 | fixed | `keys.rs` `EscapeOutcome::ClearQuery` |
| K5 | コンパクトバーの Esc も通常の Esc ラダー。Ctrl+K は飲み込み、Ctrl+E は選択行を編集 | `Shape.cs:149`, `Palette.cs:639`, `LauncherActions.cs:43` | fixed | `keys.rs` コンパクト分岐（↑/Enter/Tab/→ のみ無視） |
| K6 | コンパクトバーの ↓ は展開して先頭を選択 | `Shape.cs:126-131` | fixed | 同上 |
| K7 | Tab（何もすることが無い時） | 何もしない | intentional | DEC-0005 でユーザー承認の「AI に聞く [Tab]」ピル。2026-12-16 に設定 `ai.quickAskTab`（既定オフ）のオプトインへ変更 |
| K8 | PageUp/PageDown/Home/End は一覧を動かさない（検索欄のキャレット操作）。AI 画面でもページ送りしない | `Palette.cs:672-756`（該当ケース無し） | fixed | `keys.rs` から一覧ジャンプを削除（テスト `page_keys_home_and_end_stay_with_the_search_field`） |

## 4. 一覧 / 順位 / 履歴 / 文言

| # | 項目 | C# | 状態 | Rust の根拠 |
|---|---|---|---|---|
| R1 | 計算カードと色カードはどちらか一方 | `PaletteRows.cs:105-115` | fixed | `state.rs` `refresh_results`（計算カードがあれば色カード無し） |
| R2 | 使用履歴は起動成功後に記録、フォールバックは記録しない | `Palette.cs:1340, 1504` | fixed | `activate`（`run_action("open")` 成功時のみ `record_launch`） |
| R3 | 「最近から消す」は空クエリ・非ピン・フォルダ外のみ | `Palette.cs:1551` | fixed | `folder_drilldown` 判定 |
| R4 | 計算カードの Enter はコピーしてパレットを開いたまま。Ctrl+Shift+Enter は「式 = 答え」をコピー（「コピーしました」） | `Palette.cs:1255`, `LauncherActions.cs:53` | fixed | `copy_calc_answer` / `CALC_COPY_EXPRESSION`（`copy_and_stay`） |
| W1 | AI 行（空の質問）: 「質問を入力してください」 | `RowVm.cs:268` | fixed | `palette/rows.rs` |
| W2 | お気に入り解除 HUD: 「お気に入りから外しました」 | `Palette.cs:1543` | fixed | `friday-backend` `lib.rs` |
| W3 | 計算 Enter HUD: 「答えをコピーしました」 | `Palette.cs:1255` | fixed | `copy_calc_answer` |
| W4 | 色 Enter HUD: 「色をコピーしました」 | `Clipboard.cs:1338` | fixed | `copy_color_primary` |
| W5 | Web 検索の題名（不明なエンジン）: 「Web で検索」 | `WebSearch.cs:23-33` | fixed | `friday-core` `palette.rs` `web_search_fallback_title`（Custom・不明は「Web」） |
| W6 | 起動/表示成功時は HUD を出さずに隠す | `Palette.cs:1497-1507` | fixed | `run_action`（`open` / `reveal` / `sys:` は `clear_hud` して `hide_requested`） |
