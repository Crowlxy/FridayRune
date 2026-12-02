# メインパネル（MainWindow / パレット）挙動パリティ

C# 旧 Friday（`E:\friday-dev\projects\Friday\src\Friday.App\MainWindow*.cs`, `Friday.Core\Palette\*`）を正として、
Rust 版パレットの挙動差分を洗い出し、状態を記録する。範囲外: Notes、ウィンドウ切り替え/管理、タイルランチャー。

状態: **fixed** = 修正済み / **match** = 元から一致 / **intentional** = 意図的に違う（理由付き） / **open** = 未対応 / **n/a** = 実装不能（理由付き）

経緯: Gemini 4 Neon → Claude Opus の WIP（3 コミット）を引き継ぎ。Gemini 差分は未検証扱いで C# と突き合わせた。
最後の WIP はコンパイル不能（文字リテラル内の生改行）だったので修正。

## 1. ホットキー / 表示・非表示

| # | 項目 | C# | 状態 |
|---|---|---|---|
| H1 | パレットのホットキー: ランチャー表示中なら（フォーカスの有無に関係なく）隠す | `MainWindow.xaml.cs:601-609` | open |
| H2 | モード専用ホットキー（ファイル/クリップボード/スニペット/タスク）は同じモード表示中なら隠すトグル。機能オフ・登録フォルダ無しならランチャー＋エラー HUD | `Clipboard.cs:192-209` ほか | open |
| H3 | 機能オフのホットキーは登録しない（Clipboard/Snippets/AI/Notes） | `App.xaml.cs:642-730` | open |
| H4 | パレットのホットキー登録失敗時は 設定 → Alt+Space → Ctrl+Alt+Space の順に試す | `App.xaml.cs:613-632` | open |
| H5 | AI ホットキーは前面アプリの選択文字列を読んでから AI アクションを開く | `AiActions.cs:47-84` | open |
| H6 | 非表示時は状態を保持し、`PopToRoot` 秒（既定 30 s）後に初期化 | `xaml.cs:420-459, 561-579` | match |
| H7 | 表示のたびに再検索 | `xaml.cs:310` | open |
| H8 | フォーカス喪失で即非表示（貼り付け中のみ例外） | `xaml.cs:194-205` | match（Rust は表示直後 200 ms の猶予あり） |

## 2. 配置 / 形 / 高さ

| # | 項目 | C# | 状態 |
|---|---|---|---|
| P1 | カーソルのあるモニター、水平中央・作業領域の 18% | `PalettePlacement.cs:52-60` | match |
| P2 | 配置計算に UI サイズ（1.0/1.1/1.2）を掛ける | `InterfaceSize.cs:63-67`, `Drag.cs:193` | open |
| P3 | モニターごとの位置記憶 | `Drag.cs:182-199` | match |
| P4 | ドラッグ中の中央線・既定高さへのスナップ | `Drag.cs:59-176` | open |
| P5 | 縮小（475→64）はアニメーションせず即時、展開のみばね | `Shape.cs:49` | open |
| P6 | 起動時は非表示 | `App.xaml.cs:164-166` | match |

## 3. キー操作

| # | 項目 | C# | 状態 |
|---|---|---|---|
| K1 | Ctrl+Shift+Enter（項目）= Ctrl+Enter（場所を表示） | `Palette.cs:709` | open |
| K2 | Ctrl+Enter（フォールバック行）= Enter | `Palette.cs:1332-1334` | open |
| K3 | Ctrl+Enter（システム操作）は何もしない | `SystemActions.cs:20` | open |
| K4 | Esc で検索語を消したら選択を先頭へ | text changed → 0 | open |
| K5 | コンパクトバーの Esc も通常の Esc ラダー | `Shape.cs:149` | open |
| K6 | コンパクトバーの ↓ は展開して先頭を選択 | `Shape.cs:126-131` | open |
| K7 | Tab（何もすることが無い時） | 何もしない | intentional: DEC-0005 でユーザー承認の「AI に聞く [Tab]」ピルを維持 |
| K8 | PageUp/PageDown/Home/End | 検索欄のキャレット操作 | open |

## 4. 一覧 / 順位 / 履歴 / 文言

| # | 項目 | C# | 状態 |
|---|---|---|---|
| R1 | 計算カードと色カードはどちらか一方 | `PaletteRows.cs:105-115` | open |
| R2 | 使用履歴は起動成功後に記録、フォールバックは記録しない | `Palette.cs:1340, 1504` | open |
| R3 | 「最近から消す」は空クエリ・非ピン・フォルダ外のみ | `Palette.cs:1551` | open |
| R4 | 計算カードの Enter / Ctrl+Shift+Enter はコピーしてパレットを開いたまま | `Palette.cs:1255`, `LauncherActions.cs:53` | open |
| W1 | AI 行（空の質問）: 「質問を入力してください」 | `RowVm.cs:268` | open |
| W2 | お気に入り解除 HUD: 「お気に入りから外しました」 | `Palette.cs:1543` | open |
| W3 | 計算 Enter HUD: 「答えをコピーしました」 | `Palette.cs:1255` | open |
| W4 | 色 Enter HUD: 「色をコピーしました」 | `Clipboard.cs:1338` | open |
| W5 | Web 検索の題名（不明なエンジン）: 「Web で検索」 | `WebSearch.cs:23-33` | open |
| W6 | 起動/表示成功時は HUD を出さずに隠す | `Palette.cs:1497-1507` | open |
