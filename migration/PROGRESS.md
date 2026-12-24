# 移行進捗ログ（PROGRESS.md）

## 2026-11-21 — Phase 0 完了
- **担当**: Gemini 4 Neon（Lead）、Claude Code (`claude-sonnet-5-5`, Effort: `medium`)、Codex (`gpt-6.2-sol`, Effort: `medium`)
- **成果**:
  - `C:\Users\hru00\Desktop\Project\Friday` の完全調査を完了（全10種ウィンドウ、パレット6モード、設定21分類、全デザイントークン・8種配色、全キーバインド＆IME配慮、Win32/COM/Shell API、SQLite/JSON/Markdown/FSN2 データ互換性、85万〜375万件ベンチマーク基準値、既存スクリーンショット群）。
  - `anomalyco/rune` (`5cbe0f9c...`) および `MasterKPG/rust-glass` (`92ca11a5...`) を `.refs/` に取得・コード調査完了。
  - `C:\Users\hru00\Desktop\Project\fridayrune` に独立 Git リポジトリおよび `migration/` 管理文書一式を作成。

## 2026-11-30 — Phase 1 完了（環境構築・Liquid Glass 基盤・PoC 検証）
- **担当**: Gemini 4 Neon（Lead）、Codex (`gpt-6.2-sol`, Effort: `high`, `P1-GLASS-01`)
- **成果**:
  - WinLibs MinGW-w64（`gcc.exe` 16.2.0 / `dlltool.exe` 2.47 / `as.exe` 2.47）を `%USERPROFILE%\.local\winlibs\mingw64\bin` に導入し、Rune (`5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1`) のビルド・DX12 描画・日本語セグメンテーション（`segmenter-dictionaries`）を検証完了。
  - `assets/` に既存 Friday のフォント（11 TTF）・ブランド素材・Motion JSON・AI SVG（41 ファイル）をコピー。
  - 4 クレート構成（`friday-core` / `friday-glass` / `friday-ui` / `friday-app`）を構築し初期 PoC コミット `554acf3` を記録。
  - **実機 Liquid Glass エンジン (`friday-glass`)**:
    - 物理ベース Liquid Glass WGSL シェーダー（連続角丸 SDF、ベベル＋ドーム法線、Snell 屈折、8 波長 Cauchy / RGB / 1-ray 色収差分散、13 タップ Jimenez ブラーピラミッド＋バイキュービック補間、背景輝度適応ベール、Fresnel リム光沢＋ポインターシーン、4x 回転グリッド SSAA）。
    - 動的ユニフォームリング（16 スロット・256B アライン）＋ `Rgba16Float` 独立レイヤーパイプライン対応＋ `site.origin` 補正（ポップオーバー / Quick Look / ダイアログでも破綻なし）。
    - **Windows 背面リアルタイム取得 (`desktop_win32.rs`)**: DXGI Desktop Duplication (`IDXGIOutputDuplication` + D3D11 GPU クロップ + 静的デスクトップ上でもドラッグ追従可能な GPU スナップショット + マルチモニタ負座標・DPI 物理境界・画面回転 90°/180°/270°・`WDA_EXCLUDEFROMCAPTURE` 自己除外・`pause()` 確実解放・RAII ガード）。

## 2026-11-30 — Phase 2 完了（全 UI 再構築・実機/Headless 検証・GATE 1 提出準備完了）
- **担当**: Claude Code (`claude-sonnet-5-5`, Effort: `high`, `P2-UI-01`)、Gemini 4 Neon（Lead 統合・目視比較・実機検証）
- **成果**:
  - `friday-ui` にて Friday 全主要画面を Rune ネイティブ実装：
    - メインパレット 6 モード（ランチャー / ファイル検索 / クリップボード履歴 / スニペット / タスク / AI）、コンパクト展開ばね（64↔475px）、1.0×/1.1×/1.2× スケール、引数チップ、計算/単位/色カード、空状態（はじめに / `:?` 一致なし）、共有切断バナー、左下メニュー、操作メニュー（`Ctrl+K` 検索付き）、種別フィルタ、Quick Look（`Ctrl+Y`）、本文検索スケルトン、確認ダイアログ、HUD トースト。
    - 設定ウィンドウ（不透明 `SurfaceSolid`、4 区画全 21 分類、リアルタイム設定検索、戻る/進む、Shortcut Recorder、WindowModePicker、InterfaceSizePicker、8 種配色スウォッチ、Liquid Glass 調整＋診断、ウィンドウ管理ベクターアイコン、AI プロバイダー一覧、`準備中` バッジ、About）。
    - サブウィンドウ（Notes 編集窓・書式バー・`Ctrl+F`、Tile Launcher・`#D4645C` 赤画鋲・タブ・サイズ切替、Window Switcher・3px ニュートラル枠）。
  - 全検証通過：`cargo fmt --all -- --check` 0、`cargo clippy --workspace --tests -- -D warnings` 0、`cargo test --workspace` **32/32 合格**、`cargo build --release --bin friday` 0、全 23 シーン Headless PNG 目視確認合格、Windows 実機起動・アイドル CPU 0.0% 確認済み。
- **現在の状態**: **GATE 1 承認待ち（Phase 3 以降には未着手）**。


## 2026-12-01 — Phase 2 改訂版（GATE 1 v2：Windows 11 ネイティブ Acrylic + 軽量化 + 内部 UI 洗練）
- **担当**: Gemini 4 Neon（Lead・メモリ/ビルド軽量化・実測）、Claude Code (`claude-sonnet-5-5`, Effort: `high`, `P2-UI-03`)
- **成果**:
  - `DEC-0005` に基づき `friday-glass` を撤去し、Rune `windows-system-material`（Windows 11 ネイティブ Acrylic＋ぼかし）と不透明（`SurfaceMaterial::Opaque`）の 2 系統へ切替。
  - パレット外枠 UI は維持したまま、白/黒アルファランプ、`ScrollFade(16)`、`AI に聞く [Tab]`、同心角丸 `backdrop_blur(18)` ポップオーバー、設定「背景マテリアル」調整を実装。
  - 43 MB 埋込 CJK フォントを DirectWrite システムフォントへ切替え、`tooling` feature 分離＋thin LTO＋strip により、リリース exe `21.76 MB`（-78%）、起動 CPU `0.500s`（約 5 倍高速化）、Working Set `109.40 MB`（-29 MB）、静止時 CPU `0.0%` を達成。
  - 全検証通過：`cargo fmt --all -- --check` 0、`cargo clippy --workspace --tests -- -D warnings` 0、`cargo test --workspace` **31/31 合格**（`friday-core` 9 / `friday-ui` 22）、14 シーン PNG 目視確認合格、Windows 11 実機起動＆計測完了。
- **現在の状態**: GATE 1 v2 フィードバック受領 → GATE 1 v3 へ反映。

## 2026-12-01 — Phase 2 改訂版 v3（GATE 1 v3：UI 内 `rust-glass` 品質 Glass + コンパクト実ばね + 「アクリル」表記統一）
- **担当**: Claude Opus (`claude-opus-5-5`, Effort: `high`, `P2-UI-OPUS-01`)、Gemini 4 Neon（Lead・`friday-ui-glass` 光学シェーダー設計＆sRGB/法線/入れ子UV/透過合成仕上げ・検証）
- **成果**:
  - **UI 内半透明 GPU Glass (`friday-ui-glass`)**: `MasterKPG/rust-glass` 準拠の 3 プリセット（`REGULAR` / `THICK` / `CLEAR`）を Rune `EffectSite::backdrop` 上に実装。知覚 sRGB 光学演算・C1 連続内部法線（45° シーム 0）・極細 1px 指向性スペキュラリム・色付きドロップシャドウ・Windows 11 アクリル上の透過アルファ保持・隔離レイヤー内入れ子 Glass の UV 整合を完了し、`.refs/rust-glass/preview/*.jpg` と目視比較して同等以上の品質を確認。
  - **Opus による UI 全面適用 (`P2-UI-OPUS-01`)**:
    - `THICK`: Ctrl+K 操作メニュー、左下メニュー、種別フィルタ、引数候補、Quick Look、確認ダイアログ、Notes スイッチャー。
    - `REGULAR`: 計算・単位カード、色カード、`AI に聞く [Tab]` チップ、HUD トースト、Notes 浮動ピルバー＆書式バー、分割プレビューステージ、Tiles アクティブタブ＆サイズバー。
    - `CLEAR`: Quick Look `閉じる Esc` ピル、Tiles アクティブサイズボタン。
    - 設定ウィンドウは引き続き不透明・ガラス不使用を維持。
  - **コンパクト ↔ 拡張 ばね修正 (`motion.rs`)**: `text_input` の `Tx::instant()` に抑止されない解析解 `DampedSpring`（period `0.4s`, `ζ = 0.8`）＋ `body_reveal` スライド＋ベールを実装し、文字入力・Backspace・`↓`・`Esc` の全遷移と Reduce Motion 即時着地をユニットテストで保証。
  - **表記統一**: 「アクリル＋ぼかし」を全コード・設定 UI・テストから撤去し、すべて **「アクリル」** に統一（該当残存 0 件）。
  - **全検証通過**: `cargo fmt --all -- --check` 0、`cargo clippy --workspace --tests -- -D warnings` 0、`cargo test --workspace` **43/43 合格**（`friday-core` 9 / `friday-ui-glass` 2 / `friday-ui` 32）、軽量リリース exe **`21.81 MB`**、全 15 シーン Headless PNG 目視確認合格、Windows 11 実機スモーク確認済み。
- **現在の状態**: GATE 1 v3 フィードバック受領（「縁と白い光が安っぽい」）→ Neon 光学監査＆v4 改修へ反映。

## 2026-12-01 — Phase 2 改訂版 v4（Neon 光学監査：Apple Liquid Glass HIG & `rust-glass` 準拠の縁・光沢・配置見直し）
- **担当**: Gemini 4 Neon（監査・シェーダー再設計・UI 配置整理・全 16 シーン目視検証）
- **監査で特定・修正した 5 点**:
  1. **斜め光源と三重の白い曇り撤去**：光源を `rust-glass` / Apple 準拠の頭上オフセット（`normalize(-0.32, -0.95)`）へ変更し、広大な 34pt `inner_glow`・太い `halo`・長い `soft` テールを撤去。
  2. **ダークモード減衰と極細クリスタル縁**：`rust-glass` `paint.rs` 準拠のダーク減衰（`rim * 0.62` / `rim_base * 0.45` / `inner_glow * 0.30`）＋極細 `0.66–0.72pt` ガウシアン反射＋対角コーナー光沢により、白い枠線感ゼロの繊細なカットガラス縁を実現。
  3. **小コントロールの `k` スケーリング追加**：`28pt` ピル（`AI に聞く Tab` / `閉じる Esc` / `Notes` / `Tiles`）のベベル幅・屈折・影を高さ比 `k` で比例縮小。
  4. **縁のアルファ急増抑制**：`+ rim_a * 0.85 → + rim_a * 0.22` に抑え、アクリル透過面上で縁だけ白枠として浮く現象を解消。
  5. **Apple HIG に基づく配置整理**：分割ペイン内の埋め込みプレビュー枠（`files` / `clipboard` / `snippets`）の厚いガラス枠を外して落ち着いた半透明面（`card_fill`＋1px 境界）へ変更し、浮遊オーバーレイ（Ctrl+K・Quick Look・HUD・ピル）の立体階層を際立たせた（`files` 初フレーム `331ms → 86.9ms` に高速化）。
- **検証結果**: `cargo fmt` 0、`cargo clippy --workspace --tests -- -D warnings` 0、`cargo test --workspace` **43/43 合格**、リリース exe **`21.81 MB`**、ライト版 Ctrl+K を含む全 16 シーン PNG 目視監査合格。
- **現在の状態**: **GATE 1 v4 承認待ち（Phase 3 以降には未着手）**。

## 2026-12-01 — Phase 3 リリース検証・配布完了

- **検索**　307,489 件の FSN2 で構築 300.54 → 120.56 ms、読込合計 341.19 → 162.17 ms、ヒープ 59.28 MB。クエリ p50 は `pdf` 4.18 → 3.70 ms、`C:\Users\hru00` 4.54 → 4.26 ms。同じコピーで変更前後 10 ハッシュが一致した。307,478 件の先行記録とは 3 ハッシュが変更前から異なる。全工程とクエリ別の数値は [BENCHMARKS.md](BENCHMARKS.md#phase-3-検索最適化2026-12-01)。
- **Windows 常駐**　トレイが使えるときは非表示で起動する。Rune ホットキーをイベントループ開始後に登録し、登録できないショートカットをトレイに表示する。旧版常駐中の 4 競合と、新版二重起動でのパレット再表示を実機確認した。隔離した実データから 307,604 件（手動項目込み）、`見積` 15 件、タイル 1 タブを確認した。
- **データ互換性**　旧 tiles.json のグリッド・サイズ・`Folder` を保持する。SQLite へのテキスト保存を旧版の `kind = 'text'` に揃え、FTS5 トリガー付きで検証した。Win32 のクリップボード書き込みに所有 HWND を指定し、他アプリのロック中は次のポーリングで再試行する。失敗した JSON/Markdown 置換で元ファイルを削除しない。
- **実機比較**　新版の 4 秒 → 6 秒で Private WS 0.36 → 1.30 MiB、総 WS 1.11 → 3.59 MiB、Private Commit 158.41 → 158.44 MiB、ハンドル 486 → 488、スレッド 27 → 28。CPU 差分は 0.000000 秒。旧 C# と生のバイト値を含む比較は [BENCHMARKS.md](BENCHMARKS.md#phase-3-トレイ待機と配布サイズ2026-12-01)。
- **検証・配布**　ワークスペースの fmt と Clippy（`-D warnings`）に合格し、228 テスト（検索 178 件）が通過。リリースは 26,219,008 B、PE インポートに第三者 DLL 0 件。`G:\マイドライブ\friday.exe` にコピーし、SHA-256 `FD4C2F5DB6E6AFE59EB89A9F5D26094507782D6E6123A28F98B574877864666E` の一致を確認した。

## 2026-12-01 — Phase 4 最終統合・再計測・release 配布

- Rune の透明サーフェスを固定アルファにし、可視待機の再描画を停止。File Search の安定後 Drawn は 10 秒で 0 枚、クリップボード ON のトレイ CPU 中央値は 0.000%（1 コア換算）。
- 同一 FSN2 307,824 件で初回 Launcher（トリム ON）を p50 429.233 → 50.814 ms、反復 `*.rs` の確定→描画を p50 13.660 → 3.764 ms と測定。表示→描画→非表示は 1,000/1,000。メモリの ON/OFF、GPU、およびスクロールの計測結果は [BENCHMARKS.md](BENCHMARKS.md)。
- 隔離 GUI で Acrylic / 不透明、ばね展開、非同期ディレクトリ・プレビュー、Tab 補完を確認。旧 PID 7456 は受動採取のみ。1 時間アイドルは未測定（60分実測は未実施・推測補完なし）。
- fmt、Clippy 通常／bench、全ワークスペーステスト、通常 release が通過。配布先 `G:\マイドライブ\friday.exe`、26,339,328 B、SHA-256 `b8217a4bec394ad4de9d646555ad693b24c8212ac91f6e6a950e46d3fc5c6267`。

## 2026-12-01 — Phase 4 実 OS アイコン抽出・描画 & ホットキー再登録対応

- **実アイコン抽出（`friday-core` / `friday-backend`）**: `IShellItemImageFactory` + `SHGetImageList`（フォールバック `SHGetFileInfoW`）による Win32 実アイコン抽出、ADR-0023 準拠の余白トリミング・視覚補正・単一パス面積平均縮小（premultiplied 演算 → straight-alpha sRGB RGBA8）、遅延起動 COM STA ワーカー（非同期・待機時 CPU 0%）、512 件 LRU キャッシュ（フォルダ・一般拡張子・UNC は共有キーでディスク I/O ゼロ、アプリ／`.exe`／`.lnk` 等は固有アイコン）、および `SwitcherWindowItem.exe_path` を実装。
- **Rune UI 統合（`friday-ui`）**: `IconTextureCache`（512 件 LRU、`bitmap.id` 共有で GPU アトラスへ 1 回のみアップロード・ヒット時再アップロードなし）と検索を再実行しない `poll_icons_ready()` を接続。Launcher（行・引数ヘッダー・Ctrl+K ヘッダー）、ファイル検索（行・フォルダプレビュー子項目）、タイルランチャー（グリッド・Ctrl+F 検索）、ウィンドウスイッチャー（各ウィンドウ実アプリアイコン）に反映し、静止時アイドル 0 フレームを維持。
- **ホットキー堅牢化（`friday-app` / `friday-backend`）**: 競合時のトレイ自動再取得＆「ホットキーを再登録」メニュー追加、トレイメニューへの現在キー／競合表示＋ `%LOCALAPPDATA%\Friday\friday-hotkeys.log` 診断出力、表示直後 200 ms のフォーカス喪失保護、`HWND_TOPMOST` 最前面化、二重起動 `.on_reopen` 表示、`settings.json` の UTF-8 BOM 除去を追加。
- **検証・配布**: `cargo fmt --all -- --check`、Clippy（通常／`--features bench`、`-D warnings`）、全ワークスペーステスト **262/262 件 PASS**（新規テスト 13 件含む）。通常リリース `target\release\friday.exe`（26,404,864 B、bench マーカー 0 件）を `G:\マイドライブ\friday.exe` へ配布し、SHA-256 `fc3c736aee4d771b9369ae337d16df61e38bc8c2bb531e6b5d3dca99905ceee8` の一致を確認。

## 2026-12-01 — Phase 5 全機能統合（実バックエンド接続・AI 実行・ライブ監視・ライフサイクル管理）

- **担当**: Gemini 4 Neon（統合・コア契約・AI エンジン・ホットキー動的再登録・監査・配布）、Claude Opus（`P5-UI-REAL-CLAUDE-01`、`crates/friday-ui` 実機能接続＆テスト）、Codex（`P5-BACKEND-WATCHER-CODEX-01`、`crates/friday-backend` `ReadDirectoryChangesW` 監視＆統合テスト）
- **実バックエンド・ライフサイクル（`friday-core` / `friday-backend` / `friday-app`）**:
  - **ライブファイル監視 (`watcher.rs`)**: Overlapped `ReadDirectoryChangesW` + `WaitForMultipleObjects(INFINITE)`（アイドル時カーネル待機）、UNC・ネットワークドライブ除外、入れ子登録の親監視共有、63 ルート/スレッド分割、300 ms デバウンスによる差分インデックス更新、`Drop` 時の `CancelIoEx` + 完了待機。フォルダ追加・削除に追従して監視を動的再構成。
  - **実 AI 実行エンジン (`ai.rs`)**: `@ollama` / `@claude` / `@codex` / `@gemini` / `@chatgpt` / `@copilot` プレフィックス解決、Ollama ローカル HTTP/1.1 ストリーミング NDJSON、ローカル CLI 非同期ストリーミング（`CREATE_NO_WINDOW`）、Web プロバイダー起動、`stop_ai()` 中断、`settings.json` の未知フィールドを壊さない AI 設定永続化。
  - **システム連携＆ライフサイクル**: 登録フォルダの追加・削除・再走査＋ `snapshot.bin` 原子的保存、`HKCU\...\Run\Friday` スタートアップ登録同期（`FRIDAY_DATA_DIR` 隔離テスト時は抑止）、クリップボード非ピン留め一括削除、`friday-backup.json` エクスポート、データフォルダを開く、ウィンドウ管理 9 レイアウト（`win:thirds` 追加＋ `window_gap` 反映）、検索エンジン切替、`pop_to_root_seconds` の非表示時刻ベース自動リセット（バックグラウンドタイマー不要）、設定変更時のホットキー動的再登録（Notes / Window Switcher / Tile Launcher 含む）。
  - **アイコン抽出整理 (`icons.rs`)**: `GetDC(0)` / `ReleaseDC` を `CreateCompatibleDC(0)` / `DeleteDC` へ置換。
- **実 UI 統合（`friday-ui`）**:
  - 設定画面のファイル検索（実インデックス件数・走査状態・再走査・フォルダ追加/削除）、AI プロバイダー実一覧（モック表記撤去・状態色分け・有効切替・既定設定）、パレット AI 停止ボタン、ウィンドウ管理 9 カード実行＋間隔保存、クリップボード保存期間＆履歴クリア、検索エンジン、バックアップ書き出し、データフォルダを開くを実バックエンドに接続。設定タイトルバーにコンテンツ非干渉・Glass 未使用の不透明ステータス HUD を追加。
- **検証・配布**:
  - `cargo fmt --all -- --check` PASS、`cargo clippy --workspace --tests -- -D warnings` PASS、`cargo clippy --workspace --features bench --tests -- -D warnings` PASS。
  - `cargo test --workspace`: **275/275 合格**（`friday-app` 2 / `friday-backend` 25 / `friday-core` 9 / `friday-search` 174 / `friday-ui` 63 / `friday-ui-glass` 2）。UI 静止時 0 再描画テスト含む。
  - リリース `target\release\friday.exe`（26,743,296 B、`Product=Friday`、`Ver=0.1.0`、警告 0、Windows Defender スキャン `found no threats` / exit 0）を `G:\マイドライブ\friday.exe` へ配置し、SHA-256 `4B89A9BA314C7EA062DC089F5288C3EE2FE54268F01A516B6113FDB3481589DD` の一致を確認。

## 2026-12-01 — `rust-anything` 動作移植調査・パリティ全面改修・3 エージェントクロス監査

- **担当**: Gemini 4 Neon（Lead・`rust-anything` パイプライン実証・`friday-core` 刷新・統合・監査後最終修正）、Codex (`gpt-6.2-sol`, High: コア/バックエンド監査・`friday-backend` セキュリティ＆データ互換改修・`rust-anything` クロス監査)、Claude Opus (`claude-opus-5-5`, High: UI/UX パリティ監査・`friday-ui`/`friday-app` 改修・`rust-anything` クロス監査)
- **`rust-anything` C# パイプライン実証（元 `Friday` リポジトリ完全非改変・`tmp/friday-ra` 隔離コピー上で実行）**:
  - 6 ユニットで `diff` / `gate` 緩和なし完全一致（**3,325 / 3,325 ケース**、`known-diffs.jsonl` 0 件）：`windowmanagement-rs` (217/217)、`calculator-rs` (654/654)、`quicklinktemplate-rs` (1,020/1,020)、`pathdisplay-rs` (466/466)、`paletteexpansion-rs` (25/25)、`argumentfields-rs` (943/943)。追加で `ollamaprotocol-rs` (524 件) / `notetitle-rs` (427 件) を記録・照合。
- **主要修正・改善（Critical / High 解消）**:
  - **計算・単位換算・色 (`friday-core/src/calculator.rs`)**: 全角正規化・`=` 開始・`-2^2=-4` 優先順位・入れ子深さ上限 200・桁区切り検証・`G12`/`G10` 有効桁・`CalculatorContinuation`・8 分類 59 単位（日本語別名・左辺式評価・SI/IEC 峻別）・CSS4/Oklch 全色書式へ刷新（`#色` の UTF-8 境界パニックも解消）。
  - **テンプレート＆ウィンドウ管理 (`friday-core/src/{template.rs, window_layout.rs}`)**: `QuicklinkTemplate`（URL エンコード対応）、`SnippetTemplate`（日時オフセット/書式/ロケール・クリップボード・UUID・引数・入れ子参照・6 修飾子）、33 種 `WindowCommands` + `WindowLayout` + `WindowSwitch` を実装。
  - **セキュリティ＆データ互換 (`friday-backend`)**: クリップボード除外マーカー（`ExcludeClipboardContentFromMonitorProcessing` / `Clipboard Viewer Ignore` / `CanIncludeInClipboardHistory=0`）・`excludedApps` / `excludedWindowTitles`・パスワード管理ソフト除外・32,000 UTF-16 上限・スニペット貼付時の非履歴マーカー付与・前面ウィンドウ記憶＋修飾キー解放待ち `SendInput(Ctrl+V)`・`is_manageable_window` によるタスクバー/デスクトップ保護。AI 有効化検証・Ollama ループバック限定＋クラウドモデル (`remote_host`/`remote_model`) 拒否＋分割 NDJSON 復元・CLI 環境変数サニタイズ (`ANTHROPIC_*`/`OPENAI_*`/`GEMINI_*` 等)・`@gemini` ブラウザ引き渡し・32,000 文字上限・stderr 別スレッド排出。旧 Friday の `{"snippets":[...]}` / カスタムコマンド (`file`/`args`/`workingDirectory`) 互換、壊れた `settings.json` 上書き防止、ノート保存失敗の UI 伝播・同名回避・タスク切替の CRLF 保持＆コードフェンス除外、`Index::content_candidates` 本文検索、日本語フォルダ絞り込み UTF-8 安全化、Yahoo! JAPAN / Custom 検索 URL、`OrdinalIgnoreCase` パス短縮。
  - **UI / UX パリティ (`friday-ui`, `friday-app`)**: Notes 画面切替・非表示・終了時の自動コミット＆エラー保持＆偽モック表記撤去＆実フォルダを開く、クリップボード `defaultAction` 遵守＋実前面アプリ名表示＋ピン留め専用 `Ctrl+1..0`、スニペット実展開＆引数入力送信＆ライブプレビュー、スイッチャー実クリック＆数字キー `1..9,0`、ドラッグ設定反映、計算継続 `Ctrl+Enter`・エラーガード、フォルダ階層スタック、AI 回答コピー、ショートカット記録優先、`Shift+Esc` ルート復帰。
- **検証結果**: `cargo fmt --all -- --check` PASS、`cargo clippy --workspace --tests -- -D warnings` PASS、`cargo clippy --workspace --features bench --tests -- -D warnings` PASS、`cargo test --workspace` **332/332 PASS**。

## 2026-12-02 — Phase 6 中長期パリティ完全化・監査残余解消・実メモリ/CPU/GPU 徹底最適化

- **担当**: Gemini 4 Neon（Lead・`friday-core`・`friday-search`・`friday-ui-glass`・`friday-app` 独立遅延マルチウィンドウ統合・トレース解析・実測ベンチマーク）、Codex（`PARITY-PERF-BACKEND-CODEX-01`、`crates/friday-backend` ネイティブ機能・パリティ修正・遅延ワーカー化）、Claude Opus（`PARITY-PERF-UI-CLAUDE-01`、`crates/friday-ui` リスト仮想化・中長期 UI 機能・監査修正）
- **監査残余（Medium / Low）＋中長期パリティ全件解消**:
  - **`friday-core`**: `NoteTitle` 移植 (`note_title.rs`)、`WindowActionMemory<K>` サイクル/復元、`Calculator` NFKC 互換分解・`G17+` 書式・4096 UTF-16 上限、`SnippetTemplate` グラフェム単位 `cursor_from_end`、`argument_field_width` ＆ 0.4s/ζ0.8 ばね、`PreviewContent::Image`、`WindowCycleMode`・全 CRUD / バックアップインポート / ライブサムネイル / Raw Input / `poll_preview_ready` 契約。
  - **`friday-backend`**: モニター別 DPI ＋ DWM 表示枠補正＋ウィンドウ配置サイクル/復元、貼付前クリップボード変更検知＋全左右修飾キー解放待ち、AI CLI Job Object プロセスツリー終了、Ollama 括弧なし IPv6 拒否、設定保存エラー伝播、Quicklinks / Custom Commands / Snippets CRUD、ロールバック付きバックアップインポート、Notes `+`/タブ/コードフェンス/CRLF 保持/予約デバイス名回避、WIC/Shell 実画像デコード、`PrintWindow` ライブサムネイル (`thumbnails.rs`)、イベント駆動 Win32 Raw Input (`raw_input.rs`)、`poll_preview_ready()` 分離、遅延ワーカー起動＋ `release_idle_caches()`。
  - **`friday-ui`**: 全リスト（Launcher / File Search / Clipboard / Snippets / Tasks）`El::virtual_rows` 仮想化＋行記述子キャッシュ、実画像プレビュー＆Quick Look、ライブサムネイル描画、Tile Launcher 編集・移動・タブ管理 UI、Notes ライブ Markdown 装飾ショートカット、設定画面全 9 ホットキーレコーダー＋CRUD＋バックアップインポート＋`WindowCycleMode`＋グローバルスニペット展開＋`clipboard_default_copy` 接続、独立ウィンドウ別ビュー公開＋`FridayUiState::for_window`。
  - **`friday-ui-glass`**: スロット別 `set_scissor_rect` カリング＋ミップ段数 6→5。
  - **`friday-search`**: `PackedAlias` 16B→12B ビットパック、`DirTable`/`FlatDirPaths` 連続アリーナ化（61,165 個別確保→1）、`within()` Unicode 大文字小文字非区別対応、`load_snapshot` 後 `shrink_to_fit()`。
  - **`friday-app`**: `.windowless()` トレイ待機、UI スレッド単一 `SharedBackendHub` による 4 二次ウィンドウの遅延 `rune::open_window()` 生成（Settings/Notes は `CpuFirst::Only` 0 VRAM）、Notes HWND 貼付許可登録、60 ms 遅延非表示トリム同期。
- **実測改善（詳細: `migration/BENCHMARKS.md`）**:
  - トレイ常駐（Trim OFF）：Private Commit **170.04 → 48.43–49.16 MiB（-71.5%）**、Private WS **103.14 → 41.86–42.38 MiB（-59.1%）**、GPU 専用＋共有 **54.34 → 0.00 MiB（-100%）**、ハンドル **474 → 188（-60.3%）**、スレッド **29 → 24**、アイドル CPU/GPU **0.000% / 0.000%**。
  - 動作中（File Search `pdf` 200 件、Trim OFF）：Private Commit **245.42 → 191.14 MiB（-22.1%）**、GPU 専用 **43.49 → 26.63 MiB（-38.8%）**、GPU 共有 **55.54 → 34.66 MiB（-37.6%）**、連続検索 CPU **60.17% → 16.98%（-71.8%）**、連続スクロール CPU **23.22% → 17.05%（-26.6%）**、連続スクロール GPU **11.38% → 3.25%（-71.4%）**。
- **検証結果**: `cargo fmt --all -- --check` PASS、`cargo clippy --workspace --tests -- -D warnings` PASS、`cargo clippy --workspace --features bench --tests -- -D warnings` PASS、`cargo test --workspace` **393/393 PASS**（`friday-app` 2 / `friday-backend` 65 / `friday-core` 27 / `friday-search` 178 / `friday-ui` 118 / `friday-ui-glass` 3）。

## 2026-12-02 — Phase 7 UX 仕上げ・パレット配置記憶・フォルダ展開・検索省エネ化・`content:` 非同期化・設定/タイル UI 全面改修

- **担当**: Gemini 4 Neon（Lead・`friday-core` 配置モデル・`friday-search` 省エネ＆精度最適化・`friday-backend` `content:` 非同期化＆UTF-8 クラッシュ根絶・`friday-app` 配置記憶＆タイル起動統合・全ロード画面スケルトン UI・最終検証）、Codex（`POLISH-BACKEND-CODEX-02`、`crates/friday-backend` ADR-0170 Raw Input デスクトップダブルクリック・`palette-positions.json`・未索引フォルダ走査）、Claude Opus（`POLISH-UI-CLAUDE-02`、`crates/friday-ui` `→` フォルダ掘り下げ＆パンくず・設定 UI テーマ/ドラッグスライダー/ホットキー刷新・タイルランチャー全面改修）
- **主要実装**:
  - **パレット配置＆位置記憶**: カーソルモニターの中央上部 18% に既定配置、ドラッグ位置をモニター別に `%LOCALAPPDATA%\Friday\palette-positions.json` へ永続化＆復元（画面外クランプ・リセット対応）。
  - **ランチャー `→` フォルダ掘り下げ＆パンくず**: Launcher / File Search 双方で `→`/`Tab` でフォルダ進入、`←`/`Shift+Tab`/`Backspace`/`Esc` で階層復帰＆元のランチャー検索語・選択復元、未索引フォルダも実ディレクトリ走査、クリック可能パンくず表示。
  - **デスクトップダブルクリック（ADR-0170 準拠）**: `WH_MOUSE_LL` 不使用の安全な Win32 Raw Input + UI Automation 空き領域判定でクリック位置へタイルランチャー起動。
  - **検索エンジン省エネ化＆精度向上**: 日本語/数字 Bloom `char_mask`・SIMD `memchr2`・4B 圧縮・8,192 件未満単一スレッド経路・複数語 `TopCandidates`・ファイル幹一致加点（`見積` -18.5%、`friday rune` p95 -30.2%、一時メモリ最大 -50.1%）。
  - **`content:` フリーズ/クラッシュ根絶＋全画面スケルトン UI**: `content:` 検索の完全非同期キャンセル化、Unicode 境界保証 `find_utf8_byte_matches`、ファイル検索・フォルダ読込・非同期プレビュー・ランチャー初回索引・AI 初回トークン待ちすべてに実画面準拠スケルトン UI を実装。
  - **設定 UI＆タイルランチャー全面改修**: テーマ/配色ビジュアルカード、ドラッグ＆クリック対応アクリル/輝度スライダー、修飾キーライブ表示＋プリセット＋クリア/復元付きホットキーレコーダー、DESIGN §10 準拠タイルランチャー（ホバー名切替ロゴ・赤頭画鋲・ブラウザ型タブ・枠線なし格子・下端固定 `Ctrl+F` 検索・窓内グラスダイアログ）。
- **検証結果**: `cargo fmt --all -- --check` PASS、`cargo clippy --workspace --tests -- -D warnings` PASS、`cargo clippy --workspace --features bench --tests -- -D warnings` PASS、`cargo test --workspace` **442/442 PASS**（`friday-app` 2 / `friday-backend` 81 / `friday-core` 32 / `friday-search` 181 / `friday-ui` 143 / `friday-ui-glass` 3）。

## 2026-12-02 — `rust-anything` (`filesearch-rs`) によるフォルダ掘り下げ C# パリティ修正

- **`rust-anything` 検証 (`tmp/friday-ra/rust/filesearch-rs`)**: C# `src/Friday.Core/Palette/FileSearch.cs` を `bridge` → `record`（1,122 ケース）→ `port.rs` → `build` → `diff`（**1,122 / 1,122 exact 一致**）→ `gate` 全項目通過（緩和なし）。`FolderName` のドライブ文字・コロン境界（`a:b:c` / `ns:key.path` / `C:\` / `\\server\share\`）の差分も検出・解消。
- **`friday-core::file_search`**: `gate` 通過済みの `content_query` / `limit` / `folder_name` / `parent_name` / `format_size` / `may_recycle` および `matches_entry` / `compare_natural` / `compare_folder_entries` / `folder_placeholder` / `folder_empty_message` を実装。
- **`friday-backend`**: フォルダ掘り下げ時は C# `FolderReader` + ADR-0019 §9 と同じく常に実ディレクトリ直下のみ取得（隠し・システム除外、フォルダ先頭＋自然順、`FOLDER_LIMIT = 1000`、空フォルダ「このフォルダは空です」・読込不可「このフォルダを開けません」）。
- **`friday-ui`**: C# `MainWindow.xaml` 準拠へ修正。独自追加していたヘッダーのパンくずバーとフッターの `← / Shift+Tab で戻る`・モード表記を撤去し、検索欄フル幅＋プレースホルダ `「<フォルダ名>」の中を絞り込む…` と一覧見出しのフォルダ名表示へ統一。
- **検証結果**: `cargo fmt --all -- --check` PASS、`cargo clippy --workspace --tests -- -D warnings` PASS、`cargo clippy --workspace --features bench --tests -- -D warnings` PASS、`cargo test --workspace` **446/446 PASS**（`friday-app` 2 / `friday-backend` 81 / `friday-core` 36 / `friday-search` 181 / `friday-ui` 143 / `friday-ui-glass` 3）。

## 2026-12-02 — v0.2.0: GitHub Releases 自動更新・OSS 公開・タイルランチャー起動修正と旧 Friday パリティ監査

- **担当**: Claude Opus 5.5（Lead・統合・最終 UI/UX 監査）、Codex `gpt-6.2-sol`（High: 更新機構 / High: 機能パリティ監査 / Medium: ブラウザ URL ドロップ）、Gemini 4 Neon（High: タイルランチャー起動修正・窓サイズ移植）、Claude Opus 5.5 子エージェント（High: 右ペイン・`content:`・更新 UI / High: UI/UX 監査 2 回）
- **実装**:
  - GitHub Releases 自動更新（`friday-backend/src/update*.rs`、`--after-update` 引き継ぎ、`release.json` 生成 `examples/make_release_manifest.rs`、設定 › 情報 / 一般 UI）。
  - タイルランチャー: 全入口から開かない不具合を修正（フォーカス喪失即閉じ → ポインター離脱 150 ms、前面化、窓キー衝突、Rune 最小サイズ）。マス数からの窓サイズ（`friday-core/src/tile_sizing.rs`）、UI・文言・メニュー・タブ名ダイアログ・ファイル/フォルダ選択・キー操作時のみ選択枠・画鋲アニメーション・ブラウザ URL ドロップ（Rune Win32 `UniformResourceLocatorW` / `CF_UNICODETEXT`）。
  - ファイル検索/フォルダ展開: 右ペインを 16:9 枠に統一、フォルダ見本 8 件＋残件数、空/読込不可の区別、ICU による C# `CurrentCultureIgnoreCase` 同等の自然順（`culture_order.rs`）。
  - 通常パレット `content:`（引用句・`ext:`・200 件・キャンセル・一致ナビ・「一致 n+」）。
  - OSS 公開（リポジトリ公開、MIT `LICENSE`、`README.md`）。
- **rust-anything**: `update-core-rs` 1,538/1,538、`tiles-rs` 1,718/1,718、`audit-functional-rs` 1,334/1,334、`audit-pointer-rs` 728/728（全 exact・緩和なし）。
- **検証**: `cargo fmt --check` / `cargo clippy --workspace --tests -D warnings` PASS、`cargo test --workspace` **508/508 PASS**（app 7 / backend 99 / core 42 / search 181 / ui 176 / ui-glass 3）。

## 2026-12-02 — v0.2.1: タイルランチャーのタイトルバー移動・ホイールでのタブ切り替え

- **不具合**: タイトルバーを押すと窓が 432×298 → 448×337 に膨らみ（中身との隙間）、ドラッグでは窓が消えた。原因は (1) グリッド吸着用サブクラスが「移動だけ」の `WM_EXITSIZEMOVE` でも窓サイズを再計算して中央へ戻していたこと、(2) その再計算が Rune の `window.resize`（標準フレーム分 16×39 を加算）を使っていたこと。タブ切り替えで大きさが変わるときも同じ隙間が出ていた。
- **修正**: `WM_SIZING` が来た移動/サイズ変更ループだけ再計算する。窓の再配置は物理 px の `SetWindowPos`（`activation::set_window_bounds`）で行う。
- **追加**: C# `Root_PointerWheelChanged` を移植。ホイールでタブを切り替え（上 = 前）、Ctrl+ホイールでタイルの大きさを変える。メニュー・検索・ダイアログ表示中や、スクロールするほど大きいグリッドの上ではホイールを奪わない。
- **表示**: 狭いグリッド（4 列・小）で空タブの案内文が右端で切れていたのを、読点で 3 行に分けて折り返すよう修正。
- **検証**: 実機（出荷 exe）でタイトルバーのクリック後も 432×298、ドラッグで (+150, +81) 移動、ホイールで 432×298 ⇄ 284×198 の正確な大きさで切り替え（中心維持）。`cargo test --workspace` **509/509 PASS**、clippy（lib/bin/tests）`-D warnings` PASS。

## 2026-12-03 — ウィンドウ管理の C# 版互換

- 列挙、同一アプリ・モニター・文字の絞り込み、Alt を離して確定、DWM サムネイル、全 33 配置コマンド、パレット操作、設定ファイルを移植
- rust-anything は切り替えの 749 件と配置の 1,198 件が完全一致し、両方の gate が通過
- 項目別の差分と検証条件は [WINDOW_MANAGEMENT_PARITY.md](WINDOW_MANAGEMENT_PARITY.md) を参照

## 2026-12-03 — ウィンドウ管理の仕上げ

- 中断した WIP のテスト更新を完了し（IME の数字テストは欄を表示してフォーカス）、`cargo test --workspace` と clippy を通過。ウィンドウ管理の全項目が「済」または理由つきの「意図的に違う」

## 2026-12-03 — メモの C# 版との照合

- 窓の復元、ノート一覧、改名とごみ箱、300 ms の自動保存、Ctrl+F の一致箇所へのスクロール、設定とパレットからの入口を C# 版に照合した。
- ファイル更新時刻とサイズを保存前に照合し、外部から書き換えられた場合は別ファイルに保存する。非 UTF-8 ファイルは一覧に残し、開くと理由を表示する。
- rust-anything の旧版との照合は編集操作 13,815 件とファイル名規則 422 件がすべて一致。画面、実機確認、Rune の表示上の差分は [NOTES_PARITY.md](NOTES_PARITY.md) に記録する。
- **実機（新規プロファイル）**: `notes` セクションの無い設定と専用 `FRIDAY_DATA_DIR` で、設定の Notes トグル → ホットキー登録（再起動不要）→ ホットキーで窓を開く → 入力 300 ms で自動保存 → Ctrl+N → Ctrl+P で検索して開く、までを確認。ワークスペースのテスト・clippy・fmt は全て通過。
- 80 行のノートで 560×400 と最小 440×180 を実機確認し、本文がスクロールしてフッター（文字数・書式ボタン）が窓内に残ることを確認。

## 2026-12-03 — メインパネル（パレット）の C# パリティ

- **対応**: ホットキー（H1–H4, H7: 表示中のトグル、機能オフ時のランチャー＋HUD、オフ機能の未登録、Alt+Space → Ctrl+Alt+Space 代替、表示ごとの再検索）、配置（P2 UI 倍率、P4 ドラッグ中スナップ、P5 縮小は即時・非表示中は形を先に確定）、キー（K1–K6, K8）、行と文言（R1–R4, W1–W6）。表は `migration/MAIN_PANEL_PARITY.md`、判断は DEC-0016。
- **残り**: H5（AI ホットキーの選択文字読み取り）。AI Actions 機能の移植待ち。

## 2026-12-03 — タイルランチャー パリティ第 3 ラウンド
- **担当**: Claude Code (`claude-opus-5-5`)
- **成果**:
  - `TILES_PARITY.md` の全行を確定（済／既／意図差／N/A）。マウスでのマス入れ替えとタブ上待機での移動、C# と同じキー・検索（今のタブから循環、`normalize` 照合、50 件）、タブ列の横スクロール、メニュー構成・文言、読み取り専用モード、Web マスのブラウザアイコン、グリップ 6/12 DIP。
  - 検証シーン追加: `tiles-menu` / `tiles-context` / `tiles-grid` / `tiles-move` / `tiles-overflow` / `tiles-drag`。
  - v0.2.1 の修正（タイトルバー移動で大きさを保つ、ホイールでタブ切替、`set_window_bounds`）は維持。

## 2026-12-03 — タイルランチャー パリティ第 4 ラウンド（C# ソースとの再監査）
- **担当**: Claude Code (`claude-opus-5-5`)
- **成果**（`TILES_PARITY.md` 第 4 ラウンドの行）:
  - 保存失敗を画面に出す（E12）: `notify_tiles_changed` が `Result` を返し、C# の「保存できません。変更は反映していません: …」をステータスバーへ。成功した変更はステータスバーを消す（E13）。
  - 起動成功・登録解除で C# に無い通知を出さない（G1 / E13）。隠すかどうかは今回の起動結果で決める。
  - タブ: フォーカス中の ← / → / Home / End で選択移動（D7）、✕ は先にそのタブを選ぶ（D4）、間隔 2 DIP と線の位置・色（D3）、切り替えでマス位置を保つ（D8）。
  - 検索バー表示中もホイールでタブ切替・ドラッグ可（G6 / A1）、Esc で検索を閉じると最初の登録済みマスへ（B2）、読み取り専用で空きマスの右クリックは何もしない（E11）。
  - 検索バー: 窓全体を覆って外のクリックで閉じる Rust 独自の層を撤去（C4）。バーの上のマスはクリック・ドラッグ・ホイールがそのまま効く。
  - テスト追加: ドラッグでタブ上 500 ms → 別タブへ移動、保存失敗、通知なし、タブのキー、✕、検索中のホイール（実行時のホイール入力でバーの上／マスの上）、検索中のマス操作、検索の Esc。
  - 検証: `cargo fmt --check` / clippy（lib・bins・tests、`-D warnings`）/ `cargo test --workspace` 521 件すべて成功。`tiles-*` 15 シーンを PNG で目視確認。

## 2026-12-03 — v0.2.2: Notes・ウィンドウ管理・メインパネル・タイルランチャーの C# 合わせ

- **統合**: `t3/window-management-parity` → `t3/notes-ui-parity` → `t3/main-palette-parity` → `t3/tile-launcher-parity` の順に main へマージ。競合はホットキー登録（切り替え・Notes 新規/検索・機能オフ時の未登録・Alt+Space → Ctrl+Alt+Space の代替）、パレットを隠す経路（ウィンドウコマンド後に元の窓へ前面を戻す処理と、貼り付けたまま表示・隠す前の後片付け）、アクション一覧（ウィンドウコマンドは「Command を実行」、パスのコピーなし）、`notify_tiles_changed` の `Result` 化で、両側の挙動を残して解消。ウィンドウコマンドの表示名は C# どおり「ウィンドウ: 」を付けない。
- **DEC 番号**: 各ブランチで重複した DEC-0013/0014 を DEC-0015（メモ）、DEC-0016（メインパネル）、DEC-0017/0018（タイル）に振り直した。
- **検証**: `cargo fmt` / `cargo clippy --workspace --lib --bins --tests -D warnings` PASS、`cargo test --workspace` **554/554 PASS**。出荷 exe で `tmp/window-management-live/verify.ps1`（切り替え・押したまま確定・検索・クリック・配置サイクル・パレットから配置して元の窓へ戻る・最小化/番号で復元・Delete で閉じる）全通過。専用プロファイルでホットキーからパレット・タイル・Notes の表示⇄非表示と新規ノート作成を確認。UI スナップショット 12 シーン目視。

## 2026-12-03 — パリティ監査（SUMMARY.md）H5〜H9

- **H5**: 画像のクリップを PNG + DIB でコピー・貼り付け（`e7623b6`）。
- **H6**: スニペットの `{clipboard}` が今のクリップボードと履歴を読む（`eb78df2`）。
- **H7**: Store アプリ・デスクトップ・`.url` をランチャーに出す（`bc5efd4`、`2b742ad`）。
- **H8**: 設定画面の見本の行を、保存される本物の設定に置き換え（`6b076b8`、`e026036`、`b2fe05f`、`80e8c1c`）。クリップボードの既定の動作・件数・除外、検索アクションの並び順・表示・ブラウザ、アプリの非表示・別名、パスワード管理アプリの除外。これで M3（アプリの非表示・別名）と M18（既定の動作の 3 択）も済み。
- **H9**: 共有定義（Commands とスニペット）と、共有 Command の実行の確認（`4abc803`）。
- 方針と C# との差は DEC-0021。
- **性能 A/B**（release + `bench`、`tmp/bench_post/fixtures/profile`、各 3 回の中央値、v0.2.2 = `9f35204`）:
  - H7 の時点でトレイ常駐の private commit 46.0 → 49.4 MiB、ハンドル 226 → 386、スレッド 19 → 23（Store アプリ列挙のシェル拡張が残る）。他のコミットは差なし。
  - Store アプリの列挙を子プロセスに移して解消: v0.2.2 / 修正後 = private commit 45.7 / 46.1 MiB、ハンドル 225 / 231、スレッド 18 / 19、ワーキングセット 12.1 / 11.9 MiB、ランチャー表示後 181.8 / 180.8 MiB、設定表示後 186.6 / 186.2 MiB、バックエンド起動 29 / 33 ms、索引完了 192 / 207 ms（回ごとの揺れ ±10 ms 程度）。トレイ常駐 5 秒の CPU は 78 / 47 ms。
  - 共有定義は作業スレッドで読む（起動・設定変更で UI スレッドを止めない）。設定 › アプリの一覧は、カタログを作り直すまで並べた結果を使い回す。

## 2026-12-03 — パリティ監査 H10（AI Actions）

- AI Actions のホットキーで前面の選択文字を読み、7 つの操作から選んで、送る文を確認してから送る。答えは Ctrl+Enter で元の場所へ置き換える。クリップボード履歴の「AI で…」からも使える。方針と C# との差は DEC-0022。
- 検証: `friday-core` の単体テスト 3 件（指示文、UTF-16 の上限、確認表示の境目）、UI テスト 3 件（一覧 → 確認 → 送信 → 置き換え、貼り付け先が変わったときのコピー、履歴からは貼り付けない、自由に聞く、読めなかったとき）。メモ帳で全選択した日本語と絵文字を子プロセスで読めることを確認（55 ms）。シーン `ai-actions` / `ai-actions-confirm` を目視。実際の AI への送信は行っていない（テストはモック）。
- H11（ChatGPT / Microsoft 365 Copilot のアプリ内回答）は保留: OAuth のクライアント登録と資格情報の保存（DPAPI）が要り、この PC の契約・認証情報なしでは作れず確かめられない。

## 2026-12-03 — パリティ監査 M1〜M12

- M1（Windows の設定 66 ページ）、M2（一致の強調）、M4（ランチャーのスニペット）: `4217e97`。M5（`{selection}`、スニペットの編集・複製・作成）: `f97f3e9`。M3・M18 は H8 で済み。
- M6（引数付きスニペットのキーワード展開、IME 変換中は展開しない）、M7（Alt+Enter で開いたまま貼り付け）、M8（タスクの切替の失敗を表示）、M9（ゴミ箱へ移したファイルを隠す）、M10（候補を選んだら一覧を閉じる）、M11（設定の区画名で検索）、M12（`\?\` のパス）。
- 保留: M6 の展開通知（別の通知窓が要る）と UI Automation のパスワード判定（常駐の UI Automation を避ける）。理由は DEC-0023。
- 検証: 各項目に UI テスト・バックエンドテストを追加。`friday-core` 60、`friday-backend` 133、`friday-ui` 219 件 PASS。`cargo clippy --workspace --lib --tests --bins` 警告なし。キーワード展開の実機確認はしていない（Raw Input の経路はテストで動かせない）。

## 2026-12-03 — パリティ監査 M13〜M21

- M13（ファイルのコピー、メールアドレスの種類）、M14（500 件より古い履歴の検索）、M15（リンク・メールの判定）、M16（使った項目を先頭へ、Friday のコピーを履歴へ）、M17（暦日の見出し）、M19（会話の文脈）、M21（ブラウザへの引き渡しを確認経由に、URL に質問を入れない）。M18 は H8 で済み。方針は DEC-0024。
- M6 の追加修正: 引数があれば常に尋ねる、前面に出られなければ閉じる。
- 検証: M1〜M12 の時点で `friday-app` 8、`friday-backend` 131 + 3 ignored、`friday-core` 60、`friday-ui` 219 件 PASS。M13〜M17 の時点で backend 137 + 3 ignored、ui 219 PASS。M19・M21 のテストを追加して該当分 PASS。`cargo clippy --workspace --lib --tests --bins` 警告なし。

## 2026-12-03 — パリティ監査 M20

- AI の設定: 既定のモデルの選択（自動・AI ごとの既定・モデル）、Ollama のモデル一覧（開いたときだけ別スレッドで読む）、モデルを隠すスイッチ、実行ファイル・接続先の編集、C# と同じキーの書き込み。方針は DEC-0025。
- 検証: `friday-core` 60、`friday-backend` 142 + 3 ignored、`friday-ui` 221、`friday-app` 8 件 PASS。`cargo clippy --workspace --lib --tests --bins` 警告なし。Ollama の実機接続は確認していない（ローカルの疑似サーバーで `/api/tags` の読み取りを確認）。

## 2026-12-03 — パリティ監査 M22・M30

- M22: 配布フォルダから起動したときのセットアップ（確認 → 導入先へ写す → スタートメニュー・デスクトップのショートカット → 入れた版を起動）、ショートカットの向け直し、設定「情報」の「ログ」「アンインストール…」（行の中で確認、データも消すかを選べる、終了後に消す）。はじめての案内は保留。方針は DEC-0026。
- M30: 無題ノートの自動タイトルを C# に合わせた（語中の `_` を残す、`\*` などのエスケープは `\` ごと残す、`./x/**/*.json` を崩さない）。
- 検証: `friday-core` 62、`friday-backend` 145 + 3 ignored、`friday-ui` 222、`friday-app` 8 件 PASS。`cargo clippy --workspace --lib --tests --bins` 警告なし。ショートカットの作成は一時フォルダで確認。実際のセットアップとアンインストールは実機で動かしていない（自分のプロファイルを書き換えるため）。

## 2026-12-03 — パリティ監査 M23

- `friday.log`（1 MB で回す）、警告のログ化、panic の記録、起動の 1 行。方針は DEC-0027。
- 検証: `friday-backend` 147 + 3 ignored PASS（日時の書式、1 MB での回転のテストを追加）。`cargo clippy -p friday-backend --lib --tests` 警告なし。

## 2026-12-03 — パリティ監査 M31

- OS のアニメーション効果オフで、ウィンドウの動き・パレットのばね・ノートの空表示の瞬きを止める。方針は DEC-0028。
- 検証: `friday-ui` 223 件 PASS（4 通りの組み合わせのテストを追加）、`cargo clippy -p friday-ui --lib --tests` 警告なし。Windows の設定を実際に切り替えての確認はしていない。

## 2026-12-03 — パリティ監査 M24・M25・M29

- M24: 右下の通知（ショートカット登録の失敗、更新の用意・完了、インストール、設定ファイルの作成・警告）。方針は DEC-0029。
- M25・M29: 設定ファイルの初回作成、型の合わない値で既定値起動と保存拒否、空の `taskInbox`、重複した個人コマンド。方針は DEC-0030。
- 検証: `friday-core` 62、`friday-backend` 151 + 3 ignored、`friday-ui` 223、`friday-app` 8 件 PASS。`cargo clippy --workspace --lib --tests --bins` 警告なし。debug 版を一時データフォルダで起動し、通知が右下に出てパスが折り返すこと、`friday.log` に書かれることを確認。

## 2026-12-03 — パリティ監査 M6（展開の通知）・M26・M27・M28

- M6: スニペットの「挿入時に通知する」と、キーワード展開後の短い通知（DEC-0023 の保留を解除）。
- M26: 検索エンジンを C# の名前で書く（`Yahoo` → `YahooJapan`）。M27: 初回の settings.json に C# の既定値。M28: 7e78925 で対応済み。方針は DEC-0031。
- 検証: `friday-core` 62、`friday-backend` 153 + 3 ignored、`friday-ui` 223、`friday-app` 8 件 PASS。`cargo clippy --workspace --lib --tests --bins` 警告なし。通知の実機表示は確認していない。

## 2026-12-03 — 低優先度のパリティ監査 D1・D5・W1・M3・B2-06・L22

- 直接パス、同じアプリでの絞り込み、スニペットの読み込み、Web 検索のフォールバックと、関連するコマンド名・通知文言を修正した。括弧付き Markdown リンクのノート題名を含め、6 件の回帰テストを追加した。方針と対象外は DEC-0032。
- 指定の tooling 付きテストは 454 件成功、3 件は既存の除外。ワークスペース全体の Clippy は完走し、並行作業中のアプリのトレイ項目に不要な借用の警告が 1 件出た。

## 2026-12-03 — パリティ監査 低優先度（トレイ・スタートアップ・AI）

- L-03、L-05、A-06、B2-13。保留と理由は DEC-0033。
- 検証: `friday-core` 63、`friday-backend` 159 + 3 ignored、`friday-ui` 224、`friday-app` 8 件 PASS（全体実行で既知の不安定なテスト `stages_private_release_with_cross_host_redirect` が 1 回失敗、単独の再実行 2 回は PASS）。`cargo clippy --workspace --lib --tests --bins` 警告なし。トレイの実機表示は確認していない。

## 2026-12-03 — 低優先度のランチャー監査 L23・L26・L27・L28

- ファイルとクリップボードのプレビュー、Ctrl+E の個別編集、インライン引数の初期値とフォーカス移動、クリップボードの空表示とコピー操作名を修正した。対応範囲は DEC-0034。
- 検証は `friday-core` 63、`friday-backend` 162、`friday-ui` 227、`friday-app` 8 件成功。既存の除外は 3 件。tooling 付きのワークスペース Clippy は警告 0 件。

## 2026-12-03 — Apple Liquid Glass / UI・UX 全面刷新（Sonnet 5.5 High 実装・Opus 5.5 + Neon 監査）

- **方針**: C# UI 同一性ルールを撤回し、`$apple-design`（Apple HIG / Liquid Glass 2 層モデル）を基準に全面刷新（DEC-0035 / DEC-0036）。
- **主な実装**:
  - Notes / Settings の透過・GPU・Liquid Glass 復旧（`.release_gpu_when_closed()` で閉鎖時 VRAM 0 B 維持）。
  - Window Switcher / Tile Launcher に薄い背景 `SurfaceDensity::Airy` を導入。
  - Light モード専用の光学補強（`bevel_shade`・`edge_def`・内側スペキュラハイライト・低い `light_range` 下限）を追加し、Dark モード含め泥臭い暗帯のない本家 Liquid Glass へ調整。
  - Notes のツールバー・書式バー・検索バーの同心円角丸統一＋スプリング開閉・スタッガーアニメーション実装。
  - 設定画面の配色ピッカーをテーマ別表示（Dark/Light/System）に切替、ホットキー登録 UI を 28px インラインカプセルへ刷新。
- **Opus 5.5 + Neon 監査に基づく最終修正**:
  - `Glass::Menu` のティントを `0.38 / 0.34` へ引き上げて背面テキスト透けを解消。
  - Switcher 選択カードからコンテンツ層の Glass を外し、同心 17px リング＋表面明度差に統一。
  - Window Management 無効時のホットキー記録 UI に `enabled` を貫通させ、子ボタンの `disabled(true)`・`on_press` 非付与・`toggle_hotkey_recording` ガード＋回帰テストを追加。
  - Palette `filter-button` を `glass_surface` へ移行、Settings サイドバーを 4px インセット・6px 同心角丸へ統一、ホットキー操作アイコンの休止時不透明度を 78%・押下後フォーカス復帰に対応。

## 2026-12-03 — ランチャー初回起動・トレイアイコン・ガラス描画

- Raw Input の登録上書きからの復旧を Windows の登録 API で検証した。デスクトップの DPI 別のダブルクリック、UI Automation の確認猶予、Ctrl の2タップ間隔も調整した。トレイは公式 ICO の 32px PNG を使う。
- ガラスのぼかし用テクスチャは 750×475px で 1,896,048 B → 471,048 B（テクセルからの計算値）。GPU テストで4段のパスを生成・送信した。Palette と Switcher は非表示時にぼかし用テクスチャを解放する。最後の補助ウィンドウを閉じた場合は、Rune の解放処理の後にワーキングセットのトリムを予約する。
- friday-backend 162件、friday-core 63件、friday-ui-glass 5件、friday-app 9件成功。既存の除外は3件。cargo check -p friday-app も成功。iGPU のフレーム時間と共有メモリ使用量は未計測。
- Notes 書式バーの開閉軸固定（広い窓・狭い窓・開閉反転ともドリフト 0.5pt 未満の回帰テスト追加）とダーク glass の tint 微増・rim 0.76 調整を完了し、ワークスペース全体のユニットテストで検証。

## 2026-12-04 — 非表示時のコミットサイズ調査（DEC-0037）

- 隔離データの bench ビルドで内訳を計測した。トレイのみで約 42 MB。D3D12 デバイスが約 +125 MB。各窓・検索・再走査を繰り返しても 165〜230 MB で頭打ちになり、リークはなかった。
- 通知とスニペットのトーストを CPU 描画にした。起動時の通知だけで D3D12 デバイスを作らない（166 MB → 46 MB）。
- bench: 既存のコンパイルエラー（`open_independent_window_on_ui` の引数不足）を直した。`open|close settings|notes|tiles|switcher`・`rescan`・`toast` コマンドを追加した。
- friday-app 9 件成功。`cargo clippy -p friday-app --features bench` の警告 1 件（`main.rs` の `chunks_exact`）は既存の未コミット変更のもの。

## 2026-12-04 — v0.3.0

- Apple Liquid Glass による UI 刷新（DEC-0035/0036）、Raw Input の再登録とガラス描画のメモリ削減、通知・トーストの CPU 描画（DEC-0037）を含めて 0.3.0 とした。
- 検証: `cargo fmt --check`、`cargo clippy --workspace --lib --bins --tests -D warnings`（既存の `chunks_exact` を `as_chunks` に直した）、`cargo test --workspace` 652 件成功（除外 3 件は既存）。release の `friday.exe`（FileVersion 0.3.0）を隔離プロファイルで起動し、トレイ常駐 41.3 MB を確認。

## 2026-12-04 — 非表示ウィンドウと索引のメモリ保持

- 非表示中に結果やプレビューを再生成する経路を修正した。SQLite、ウィンドウごとのミラー、検索索引の余剰容量を休止時に解放する。
- FSN2 のファイル名を連続領域に格納し、ソースを順次復元する。完全走査と差分走査は同じ専用プールを使う。
- Windows では保持ウィンドウのスワップチェーンを非表示時に縮め、描画再開前に実寸へ戻す。休止時のヒープ圧縮と Rune の CPU インスタンスバッファ解放を追加した。
- MinGW-w64 環境で対象 4 クレートのテスト 585 件成功（既存の除外 3 件）。ワークスペースのチェックと friday-app の release チェックも成功。旧 FSN2 の固定見本で再エンコード結果のバイト一致を確認した。
- Rune のウィンドウ・アップロード関連テストは 542 件成功（除外 1 件）。上流ワークスペースに vendored ソースを重ね、隔離コピーの既存 Wayland テストに Windows 用の分岐を補って実行した。

## 2026-12-11 — 二次ウィンドウの寿命と通知タイマー（Wave 2: friday-app / vendor/rune）
- M2（切り替えショートカットで指定先を開く）、M3（ウィンドウ番号による閉じる処理の競合防止）、M4（ショートカット記録中のグローバルショートカット解除）、M6（Switcher を外から隠したときの後始末）、B08 / H2 / M02（設定保存失敗時の扱い、AI・Notes のキャッシュ分離、隠れたパレットを起こさない）、M03（通知タイマーの再利用）、L4（ドラッグ URL の読み取り上限）、項目8（縮小のクールダウン後の再試行）。詳細は `DECISIONS.md`。
- 検証: `cargo test -p friday-app` 14/14 合格（追加 5 件）、`cargo clippy --workspace --lib --bins --tests -- -D warnings` 0、`cargo check -p friday-app --features bench` 0。実機での操作確認はまだしていない。

## 2026-12-11 — 外部アプリへの貼り付けの修正

- クリップボード書き込みのシーケンス番号を `CloseClipboard` 後に読むようにした（貼り付けが毎回中止されていた）。貼り付けを UI スレッドから `friday-paste` ワーカーへ移し、修飾キーは待ったうえで離す、Alt+Enter はワーカー完了後に前面へ戻す。詳細は `DECISIONS.md`。
- 検証: 実クリップボードで書き込み後の番号の一致を確認（一時テスト、削除済み）。`cargo test --workspace` 成功（追加 11 件）、`cargo clippy --workspace --lib --bins --tests -- -D warnings` 0。メモ帳などへの実機の貼り付け操作はまだ確認していない。

## 2026-12-11 — 二次ウィンドウを閉じた後の Private Commit

- 原因を調べた。増分は NT ヒープではなく GPU / ドライバーが `VirtualAlloc` したメモリ（WC ブロックと GpuShr）で、一度デバイスができると約 163 MiB の下限が残る。デバイスを持たないトレイ状態は約 48 MiB。詳細と数値は `DECISIONS.md`。
- 変更: Switcher を非表示 60 秒後に閉じる（`idle_close.rs`、再表示・再 hide との競合は世代カウンターで防ぐ）、hide 後の作業セット縮小を 1.5 秒遅らせる、bench に `heap` と `esc notes` を追加。
- 結果（3 回の中央値、hide +100 秒）: Alt+Tab のみ 185.3 → 157.1 MiB、フル操作 265.9 → 253.7 MiB（Private WS 23.9 → 13.3 MiB）。トレイ・全部開いた状態・hide +5 秒は変化なし。ハンドルとスレッドも同程度。
- 検証: `cargo test --workspace` 全件合格、`cargo clippy --workspace --lib --bins --tests -- -D warnings` 0、`cargo clippy -p friday-app --features bench --bins --tests -- -D warnings` 0。
- 未実施: パレットのデバイスを長時間アイドルで破棄する案（約 480 ms の再表示コスト）は判断待ち。Switcher 再オープンの初回描画時間は未計測。

## 2026-12-11 — 全面バグ修正・メモリ/速度最適化・実機貼り付け検証・3エージェント最終監査

- **Wave 1（Search / Backend / UI）**:
  - `friday-search`: 一時 FS エラーでの誤削除防止（`crawler.rs`）、削除ディレクトリ行の `DirTable` 自動圧縮（256行超かつ25%超）、`replace_within` の対象ソース限定高速化。
  - `friday-backend`: AI ターン ID＋世代照合＆ストリーム合流（`ai.rs`）、FSN2 復元後のバックグラウンド差分照合、`content:` リビジョン無効化、バックアップ 50 MiB 読み書き統一、クリップボード SQLite PRAGMA（WAL / `NORMAL` / `cache_size=-512` / `INCREMENTAL`）・削除/ピン DB 検証・ピン別枠化・小文字キャッシュ、監視ルート自動復帰＆ロック外 `PreparedItems` 準備、設定保存原子化、選択テキスト並列読み取り、ノートタスク差分更新、アイコン上限 512→192、`FRIDAY_DATA_DIR` 時のセットアップ抑止。
  - `friday-ui`: `NoteViewCache`（`markdown_spans`・UTF-16 長・行書式キャッシュ）、Settings › アプリ仮想化＆`AppListCache`＆安定キー、アイコン上限 512→192、`preview_synced` 重複解消、安定行キー（`row-{id}` / `split-row-{id}`）。
- **実機 QA（Codex 6.1 Terra）**:
  - 隔離 WinForms テスト入力欄にて、クリップボード `Enter` 貼り付け（`FRIDAY_PASTE_ALPHA_111` 実貼り付け＋パレット非表示＋フォーカス復帰）、`Alt+Enter` 開いたまま貼り付け（`FRIDAY_PASTE_BETA_222` 実貼り付け＋パレット前面維持）、Notes⇔Settings (`Ctrl+,`) 遷移、全 6 ホットキー登録を確認。
- **3 エージェント最終監査（Codex 6.2 Sol High / Claude Opus 5.5 Med / Gemini 4 Neon High）＆最終修正**:
  - `SharedBackendProxy::stop_ai` のキャッシュ／`ai_rev` 無効化、AI fingerprint 本文 FNV-1a ハッシュ化。
  - `begin_paste_in_place` の `paste_in_place_verify_at` クリア、`INSTANCE_SEQS` 遅延フック保護（`is_live_registered`）、`pending_hide_trim` の `Instant` 期限化、`DeadlineTimer` の panic Drop ガード。
  - watcher 復帰フォルダの `content:` 走査ルート確立、`Index::content_candidates` 重複フォルダ排除、SQLite 不正 1 行スキップ、Right Alt / Win キーの `KEYEVENTF_EXTENDEDKEY` 解放、キーワード展開中の `raw_input` ロック解放、pre-import バックアップのステージング検証、`icons.rs` コメント更新。

## 2026-12-16 — 設定画面・クリップボード・Quick AI の 4 修正

- Notes「タスクの追加先」入力欄の文字を縦中央に揃えた（他の設定入力欄と同じ箱構造）。
- クリップボード履歴の左リストで、画像クリップに実際のサムネイルを表示（`friday-backend/src/clipboard_thumbs.rs`、非同期・LRU 64 件）。フォールバックは画像グリフの中立タイル。
- Ctrl+C で選択中の項目をコピー（検索欄に選択テキストがあれば通常のコピーを優先）。クリップボード・スニペット・ファイル検索・計算/色カードが対象。
- 「AI に聞く [Tab]」を設定（`ai.quickAskTab`、既定オフ）に。設定モデル・保存・バックアップ・設定画面・設定検索に追加。
- 詳細は `DECISIONS.md`「設定画面・クリップボード・Quick AI の 4 修正（2026-12-16）」。

## 2026-12-16 — In-UI Glass: 透明度低減・コントラスト増加に対応

- 透明度低減（OS の「透明効果」オフ）でガラスが単色の板に、コントラスト増加（OS / Windows コントラストテーマ）で縁が全周で明瞭に（`GlassFlags` を `effect_data[1]` に格納、`A11yTuning`）。
- 背景輝度による明暗の自動切替は見送り（文字色がテーマ固定のため。理由と再検討条件は DEC-0038）。
- 検証: `cargo test -p friday-ui-glass`（8 件、WGSL のコンパイルを含む）・`cargo test -p friday-ui`（238 件）・`cargo clippy` / `cargo fmt --check` クリーン。`--scene launcher-actions[-light]` を `RUNE_REDUCE_TRANSPARENCY=1` / `RUNE_INCREASE_CONTRAST=1` で撮影し、差分がポップオーバー領域に限られることを確認。実機（Windows の設定変更）での確認は未実施。

## 2026-12-19 — タイルランチャー削除と残留コード整理

- **決定**: DEC-0039 に基づき、`friday-core` / `friday-backend` / `friday-ui` / `friday-app` からタイルランチャー機能および未使用の残留コード（`tile_sizing.rs`、`raw_input/desktop.rs`、`windows_view/tiles.rs`、マウス Raw Input、グリッドリサイズサブクラス、`browser_executable` / `dpi_at_point` / `pick_files` 等）を完全に削除。
- **検証**: `cargo clippy --workspace --lib --bins --tests -- -D warnings` PASS、`cargo test --workspace` 全クレート PASS（`friday-app` 12 / `friday-backend` 181 / `friday-core` 56 / `friday-search` / `friday-ui-glass` / `friday-ui` 196）。

## 2026-12-19 — Rune 最新追従（`2c731975`）・`vendor/rune` 完全廃止・追従性境界整備

- **アップグレード**: `anomalyco/rune` を `5cbe0f9c` → `2c731975`（直接 DX12 `rune-gpu` 世代）へ更新。`vendor/rune`（50 万行）・`[patch.crates-io]` 8 件・外部 `wgpu` 依存を全撤廃（DEC-0040）。
- **最適化・追従性設計**:
  - `friday-ui-glass`: `rune::wgpu` へ統一し、`Compositor::trim_caches(CacheTrim)` の段階的 GPU リソース解放（`Active` / `Rest` / `MemoryWarning`）と `DeviceKey` ベース `prewarm` を実装。
  - `friday-ui`: 全 `.on_press_tx` → `.on_press` 移行、`rune_compat.rs` 新設（`ensure_runtime_hooks`）。
  - `friday-app`: `ConfiguredOverlay` 廃止に伴う `OverlaySpec` ビルダー移行、`WindowOptions` の `glass_window_options` 集約、`windows-gnu` の `ensure_runtime_hooks()` 適用。
- **実機 QA**: 隔離起動した `release/friday.exe` にて全モード・Action Popover・Settings・`CacheTrim`（非表示 15 秒後 WS 179.4 MB → 16.7 MB、アイドル CPU 増分 +0.06s/10s）→再表示まで目視確認済み。

## 2026-12-24 — フルパス検索でフォルダ自身を表示

- `C:\…\通常業務` のように末尾 `\` なしで実在フォルダを入力すると、そのフォルダ自身を先頭に、続けて中身を表示する（従来は中身だけで、フォルダ自身を開けなかった）。末尾 `\` 付きは中身だけのまま。

## 2026-12-24 — Rune 最新 `dev` 統合（`fa30b63b` → `fe9b5cfd`・+1,222 コミット）＋ガラス先行コンパイル・共有・プロファイル最適化

- **アップグレード**: `Cargo.toml` の `rune` / `rune-motion` / `rune-markdown` / `rune-highlights` を `fa30b63b` → `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` へ更新（API 破壊なし）。
- **追加最適化（Neon ↔ Opus 5.6 High の 2 ラウンド協議・相互監査で確定）**:
  - `crates/friday-ui-glass/src/compositor.rs`（C1＋C3）: 不変パイプラインを `SharedPipelines` に分離し、ガラスなし初回フレーム後に `GpuHandle` ワーカースレッドで先行コンパイル（起動時トレイ常駐の windowless 0 VRAM は維持）、`(DeviceKey, TextureFormat)` の `Weak` レジストリでウィンドウ間共有。f16 パイプライン・ピラミッド・uniform はウィンドウ単位のまま維持し、`release_gpu` / `MemoryWarning { all: true }` で安全に解放・中止。未使用の `prewarm` を削除し、単体テスト 7 件追加（計 17 件合格）。
  - `Cargo.toml`（C2＋B）: `rune-motion` / `rune-paint` / `rune-layout` / `rune-shape` / `rune-svg` を `"z"` からワークスペース既定の `3` に戻し、`rune-host` / `rune-shell` / `rune-runtime-a11y` を `"s"` に設定（`rune-cpu-boot` / `rune-markdown` / `rune-highlights` は `"z"` 維持）。
- **検証**: `cargo test --workspace`（`friday-app` 12 / `friday-backend` 184 / `friday-ui` 204 / `friday-ui-glass` 17 他）全合格、`cargo clippy -p friday-ui-glass -p friday-ui -p friday-app --all-targets -- -D warnings` 0。
- **実測ベンチマーク（`--release --features bench`・同一シナリオ・温シェーダーキャッシュ比較）**:
  - `encode_ms`（130 フレーム総合）: max `246.40 → 207.95（Rune更新のみ）→ 6.56 ms（C1+C3+C2+B）`（**-97.3%**）、mean `2.885 → 2.221 → 0.530 ms`（**-81.6%**）、p50 `0.418 → 0.367 → 0.356 ms`（**-14.8%**）。
  - 初回ガラス描画（`open-launcher` → 500 ms 待機 → `query 1+2*3`、5 回）: `6.60 / 6.82 / 7.14 / 25.28 / 98.69 ms`（中央値 `7.14 ms`、更新前 `193.5 ms`）。バックグラウンド完了時は `1.76 ms` だが、先行コンパイル中に当たると残り時間だけ待つ。待ちなし（0 ms）は `201.2〜201.8 ms` で改善なし（二重コンパイルは発生せず）。
  - `update_ms`: p50 `1.809（旧）→ 1.928（Rune更新のみ）→ 1.813 ms（C2+B後）`、p95 `5.575 → 7.099 → 5.731 ms`。
  - `Private Commit` / `Private WS`（プロセス外計測・`heap` コマンドなし）: パレット表示中 Commit `191.81 → 163.54 MiB`（**-28.3 MiB / -14.7%**）、トレイ待機 Commit `12.73〜12.80 MiB`（GPU デバイス未生成維持）。非表示 1.5 秒後は Commit `153.65〜153.95 MiB`（Rune 更新のみ時 `150.89 MiB` 比 +2.8〜+3.1 MiB）、19.5 秒後は `Private WS 4.92 MiB` / `Commit 146.61 MiB`（Rune 更新のみ時 `4.75 MiB` / `146.34 MiB` 比 +0.27 MiB）。
  - バイナリサイズ（`bench` 付き）: `41.71（旧）→ 44.02（Rune更新のみ）→ 43.65 MiB（C2+B後、-0.37 MiB）`。

## 2026-12-24 — タスクバー誤表示修正と Windows システムツール・日本語ローカライズ検索強化（v0.4.4）

- **タスクバー誤表示修正（`friday-app`）**:
  - `main.rs` / `window_switcher.rs` で `.windows_window(...tool_window(true))` の後に `.window_options(options)` を呼ぶことで `tool_window` が上書きされていた不具合を解消（`glass_window_options` 内で `.windows(|w| w.tool_window(...))` を直接設定）。
  - `notice.rs` / `snippet_toast.rs` のオーバーレイ表示後に `activation::strip_overlay_appwindow`（`EnumThreadWindows`）で `WS_EX_APPWINDOW` を念のため解除（Rune の `DeleteTab` に加えた多層防御）。実機 HWND 検証でパレット・通知とも `TOOLWINDOW` 有効・`APPWINDOW` 0 を確認。
- **検索強化（`friday-backend/src/catalog.rs`, `win32.rs`）**:
  - スタートメニュー／デスクトップの各フォルダの `desktop.ini`（`[LocalizedFileNames]`）を 1 回ずつ読み込み、`SHLoadIndirectString` で Windows ローカライズ表示名（`コントロール パネル`、`コマンド プロンプト`、`レジストリ エディター` 等）を高速解決。元の英語名・スペース除去形（`コントロールパネル` 等）・日英略称（`コンパネ`、`control`、`regedit`、`cmd` 等）をエイリアスに自動付与。
  - `%SystemRoot%\System32`（および `%SystemRoot%\explorer.exe`）の標準管理ツール（`taskmgr.exe`, `control.exe`, `explorer.exe`, `devmgmt.msc`, `diskmgmt.msc`, `taskschd.msc`, `msconfig.exe`, `msinfo32.exe`, `mstsc.exe`, `SystemPropertiesAdvanced.exe`, `appwiz.cpl`, `ncpa.cpl`, `powercfg.cpl`, `mmsys.cpl`, `wf.msc`, `certmgr.msc`, `dxdiag.exe`、存在時のみ `gpedit.msc`）を実在確認・重複照合（表示名・英語名・`.lnk` リンク先ファイル名）のうえ登録または既存項目へエイリアスマージ。
  - `win32::shell_open_with` で `.cpl` 拡張子時は verb を null にし、`cplfile` 既定の `cplopen` で正常起動するよう修正。
  - Store アプリを含む主要アプリ（電卓・ペイント・Snipping Tool・Office・ブラウザ等）の日英エイリアスとスペース除去エイリアスを拡充。

## 2026-12-24 — 設定画面の再設計と基本操作の抜けの修正（v0.4.5）

- **設定の再設計（DEC-0043）**: ページ見出しとスイッチ、カードなしの行、ドロップダウン、確認ダイアログ、検索結果から該当行への移動。
- **できなかった操作の追加**: クイックリンク・コマンド・スニペットの編集、コマンドの有効/無効、作業フォルダーの編集とファイル選択、登録フォルダーの深さ変更（1〜20、変更後に索引し直す）、独自の検索エンジン URL（`webSearch.customUrl`）、アプリの別名編集の取り消し。
- **不具合の修正**:
  - スニペット本文で Enter を押しても改行できない、前後の空白が消える。
  - 戻る/進むで入力欄が前のページの値のまま残る。Esc が見えていないフォームを閉じる。
  - ウィンドウ切り替えを開いた位置にマウスが止まっていると、そのカードが選ばれ切り替え先が変わる。実際に動かしたときだけ選ぶようにした（絞り込みで窓の大きさが変わるときも同じ）。
- **テスト**: `settings_tests.rs` を新設（実際のポインターとキーの経路で操作する 13 件）。

## 2026-12-24 — ランチャー・Notes の UI 整理（DEC-0044）

- 行の太さ・左端の整列・薄い文字のコントラスト・プレビューの項目表・Quick Look・アクションメニューの高さ・Notes の行送りとボタン形状を見直した。
- 追加: ヘッダーの戻るボタン、フッターの画面名、色カードの RGB / HSL 表示。
- 不具合の修正:
  - 引数入力中に、切れたプレースホルダー（「スニ」など）が残る。
  - 種類メニューのアイコンがボタンと食い違う（フォルダが書類、メールアドレスがファイルなど）。対応表を 1 つにした。
  - 候補付きの引数が前にあると、後の引数の候補リストが 18 px 左にずれる。
  - 狭い Notes で、見出しメニューが 2 段の書式バーに重なる。
  - アクションメニューの区切り線が右端からはみ出す。

## 2026-12-24 — Notes のリサイズ（DEC-0045）

- Notes の 4 辺と 4 隅をドラッグして大きさを変えられるようにした。
- テスト 2 件を追加（8 方向の当たり判定、端の上でのホイール）。
- 実機（release、隔離プロファイル）: 8 方向のリサイズ、最小 440×180、ヘッダーでの移動、再起動後の復元を確認。
- 実測（release、索引なしの新規プロファイル、送信→窓の可視化）: 初回 17.0 ms、以後 15 回の中央値 4.6 ms・最大 6.5 ms。Private Commit は初回表示前 8.8 / 表示中 152.9 / 非表示 8 秒後 146.1 MiB。待機 10 秒の CPU 時間 0 ms。
