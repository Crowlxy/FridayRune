# 技術的意思決定記録（DECISIONS.md）

## DEC-0001: ビルドツールチェーンに `x86_64-pc-windows-gnu` + ユーザー領域 WinLibs MinGW-w64 を採用
- **日付**: 2026-11-21
- **背景**: 第一候補の `x86_64-pc-windows-msvc` を確認したところ、Visual Studio C++ Build Tools / Windows SDK が未導入であり、実行環境は標準ユーザー権限（非管理者）かつ元プロジェクト ADR-0001 にて商用ライセンス上の理由から MSVC Build Tools を避けていた。
- **検証結果**: 既存 `stable-x86_64-pc-windows-gnu`（`rustc 1.99.0` + `rust-mingw`）のみで Rune をビルドすると、`psm v0.1.32` のコンパイルで `gcc.exe` 不足エラーが発生し、加えて Rune README 記載のとおり `windows-link` の `raw-dylib` に MinGW-w64 `dlltool.exe` + `as.exe` が必要。
- **決定**: 管理者権限や商用ライセンス同意を不要とする公式オープンソース配布の WinLibs MinGW-w64（GCC + binutils）を `%USERPROFILE%\.local\winlibs` へ導入し、`x86_64-pc-windows-gnu` でビルドする。コードベースは MSVC でもビルド可能なポータブル構成を保つ。

## DEC-0002: 移行作業用リポジトリを `fridayrune` に独立構築し、元リポジトリ `Friday` を完全読み取り専用で保護
- **日付**: 2026-11-21
- **背景**: 元プロジェクト `C:\Users\hru00\Desktop\Project\Friday` には 98 件の未コミット変更（ガイド・オンボーディング改修等）が存在する。
- **決定**: `C:\Users\hru00\Desktop\Project\Friday` には一切書き込みを行わず、新規ワークスペース `C:\Users\hru00\Desktop\Project\fridayrune` に独立した Git リポジトリと Cargo Workspace を構築する。必要なフォント・アイコン等のライセンス確認済みアセットのみコピーして同梱する。

## DEC-0003: Rune リビジョン固定と Liquid Glass 実装方式
- **日付**: 2026-11-21
- **決定**: `anomalyco/rune` を検証対象コミット `5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1` に固定し、公式 `[patch.crates-io]`（8クレート）をルート `Cargo.toml` へ反映する。
- **Liquid Glass 方針**: Windows には macOS 26 の `NSGlassEffectView` が存在しないため、Rune の `Compositor<S>` + `wgpu` DX12 上にカスタム WGSL シェーダー（`rune-light/glass.wgsl` の物理 Snell 屈折・Cauchy 色収差・Jimenez 13-tap ぼかしピラミッドと、`rust-glass/glass.wgsl` の輝度適応ティント・エッジレンズ・スペキュラリム設計を参考に独自統合）を実装し、さらに Windows 上では `WDA_EXCLUDEFROMCAPTURE` + DXGI Desktop Duplication による実デスクトップ背景取得と接続する。

## DEC-0004: 既存アセットのライセンス取り扱い
- **日付**: 2026-11-21
- **決定**:
  - **再利用する同梱アセット**: `FridaySansUI` (SIL OFL 1.1)、`FridayMono` (SIL OFL 1.1)、`FridaySymbols-{12,16,20,24,32}.ttf` (MIT, Fluent System Icons)、`Assets/Ai/*.svg` (MIT, LobeHub)、開発者自身のブランド素材（`app.ico`, `lockup-h-*@2x.png`, `Assets/Motion/*.json`, `FridayCut.ttf` — 同一プロジェクト移行として権利者確認済み・Notice に明記）。
  - **移行対象外**: `artifacts/claunch-help/`（他社素材）、参考実装のコード・資産（AGPL-3.0 につき不使用）。
  - **オンボーディング**: 元リポジトリ作業ツリーで改修途中（未コミット）のため、Phase 2 では現行仕様（4段構成）のプレビュー対応に留め、GATE 1 でユーザーに確定方針を確認する。


## DEC-0005: GATE 1 ユーザー承認に基づく背景材質転換（Liquid Glass → Windows 11 ネイティブ Acrylic＋ぼかし / 不透明）および大幅軽量化
- **日付**: 2026-12-01
- **背景**: GATE 1 実機確認にてユーザーから「Liquid Glass は不採用」「非透過は良いので Windows はアクリル＋ぼかし」「メモリ使用量を下げたい」「パレット外枠 UI は維持しつつ内部 UI/UX は Tinycast を参考」との明示的指示を受領。
- **決定**:
  1. 自作 Liquid Glass WGSL コンポジタおよび DXGI Desktop Duplication（`crates/friday-glass`）を廃止し、Rune 組み込みの **`windows-system-material`（Windows 11 `Windows.UI.Composition` `HostBackdropBrush` + Acrylic）** および **不透明（`SurfaceMaterial::Opaque`）** の 2 系統へ切替。ポップオーバー・ダイアログ類は Rune ネイティブ `El::backdrop_blur(18)` を使用。
  2. パレット外枠（`750×475` / `750×64`、角丸 10 + continuous corners、64px ヘッダー、40px フッター、1px ライン）はそのまま維持し、内部に白/黒アルファランプ・`ScrollFade(16)`・ヘッダー右 `AI に聞く [Tab]`・同心角丸ポップオーバーを適用。
  3. 43 MB の埋込 CJK フォント（`FridaySansUI` 4 ウェイト）を撤去して Windows ネイティブ DirectWrite（`Segoe UI Variable` / `Yu Gothic UI`）を利用し、埋込は軽量アイコン/等幅/ブランドフォント（0.49 MB）のみに削減。`tooling` を opt-in feature 化し、リリースビルドに `lto = "thin"` / `strip = "symbols"` を適用。
  - **実測効果**: exe `100.25 MB → 21.76 MB (-78.3%)`、起動 4 秒 CPU `2.406s → 0.500s (4.8×)`、初フレーム `2,340ms → 68〜101ms (~25×)`、Working Set `138.42 MB → 109.40 MB (-29 MB)`、静止時 CPU `0.0%`。

## DEC-0006: GATE 1 v3 — Windows 11 ネイティブ「アクリル」外窓 + `rust-glass` 準拠 UI 内半透明 Glass + 連続ばね展開
- **日付**: 2026-12-01
- **背景**: GATE 1 v2 確認にてユーザーから以下 5 点の追加指示を受領：
  1. 背景材質ラベルを「アクリル＋ぼかし」ではなくシンプルに **「アクリル」** に統一。
  2. パレット外枠 UI は維持しつつ、UI 内部（ポップオーバー・カード・ピル・Quick Look・確認ダイアログ・HUD・Notes ツールバー・Tiles タブ/サイズバー）に **`MasterKPG/rust-glass` と同等以上の半透明 GPU Glass** を採用。
  3. コンパクト（64px）から文字入力・`↓` で拡張（475px）へ移る際のばねアニメーションが効いていなかった不具合を確実に動作させる。
  4. UI 仕上げは Claude Opus（`claude-opus-5-5`, Effort: `high`）へ委任。
  5. 検索インデックス等の実機能統合後（Phase 3〜4）に旧 Friday と実数値ベンチマーク比較を行い、徹底的な高速化・最適化を行う。
- **決定**:
  1. **新規軽量クレート `crates/friday-ui-glass/`** を構築（DXGI キャプチャなし・第 2 GPU デバイスなし・CPU リードバックなし）。Rune の `Renderer::draw_with_backdrop`（`El::effect(MARK_GLASS_*).effect_backdrop(true)`）＋ 6 段テントフィルタ・ミップピラミッド上で `MasterKPG/rust-glass` の光学モデル（`REGULAR` / `THICK` / `CLEAR`）を **知覚 sRGB 空間 1:1** で実装。
  2. `sd_squircle` の内部法線を 45° 対角線上で C1 滑らか補間し、コーナーの斜め折れ筋を完全除去。さらに `blend: None` による自前合成で Windows 11 アクリル上の透過アルファを保持しつつ未ぼかし背景の二重映りをゼロ化。隔離レイヤー内の入れ子 Glass（Quick Look 内 `閉じる Esc` 等）でもフルウィンドウ座標 UV 参照によりピクセル正確な背景合成を実現。
  3. Rune の `text_input` がキー入力時に `Tx::instant()` を設定して宣言的ばねを抑止する挙動に対し、`crates/friday-ui/src/motion.rs` に dt 非依存の解析解 `DampedSpring`（period `0.4s`, `ζ = 0.8`）を実装し、`AppSpec::poll` (`step_animations`) 駆動で文字入力・Backspace・`↓`・`Esc` の全経路で滑らかな 64↔475px ばね動作と停止後ゼロ負荷を両立。
  4. **実測サイズ維持**: リリース exe は **`21.81 MB`**（v2 比わずか +0.05 MB、初期比 -78.2%）。`UiGlassCompositor` のエンコード負荷は `+0.18 ms/frame`（デバッグ実測）。

## DEC-0007: Phase 3 — 純粋 Rust `friday-search` インプロセス統合・`friday-backend` 実 Windows サービス・Rune デスクトップ常駐
- **日付**: 2026-12-01
- **背景**: GATE 1 v6 承認を受け、モック層から本番 Windows ネイティブ実機能へ移行する。旧 C# 版 Friday は `friday_search.dll` を P/Invoke C ABI + JSON + UTF-16 変換経由で呼び出していた。
- **決定**:
  1. **`crates/friday-search` (純粋 Rust `rlib`)**: `friday_search` を C ABI (`cdylib` / `ffi.rs`) を排した純粋 Rust クレートとしてワークスペースに統合。`StrPred::eval` のゼロ確保 ASCII 高速経路・スレッドローカル `SubjectScratch` 再利用・`PreparedItems::from_snapshot_source` の Rayon 並列構築・`duplicate_aliases` 高速ハッシュを実装し、307,478 件の実索引で `*.rs` を **90.65 ms → 1.86 ms（48.7 倍高速化）** かつ全 10 クエリの結果ハッシュ 100% 一致を達成。
  2. **`crates/friday-backend` (実 Windows ネイティブバックエンド)**:
     - `%APPDATA%\Friday\settings.json`（未知キー完全保持＋アトミック書込）・`tiles.json`（PascalCase 互換）・`notes/*.md`（`- [ ]` / `- [x]` ライブ同期）・`%LOCALAPPDATA%\Friday\index\snapshot.bin`（バックグラウンド非同期読込＋未存在時 `jwalk` 自動クロール）・`usage.json` / `learning.json`・`clipboard/clipboard.db`（`rusqlite` 静的バンドル、外部 DLL 0）と完全互換。
     - Win32 API 直接呼び出しにより、スタートメニューアプリ自動検出、`ms-settings:*` Windows 設定、システム操作（ロック / スリープ / サインアウト / 再起動 / シャットダウン / ゴミ箱を空にする・確認ダイアログ付）、`ShellExecuteW` / `explorer /select` / `SHFileOperationW`（ゴミ箱移動）、`GetClipboardSequenceNumber` ゼロ CPU クリップボード監視、`EnumWindows` + `SetForegroundWindow` 実ウィンドウ切替、`SetWindowPos` 実ウィンドウ配置を実現。
  3. **Rune ネイティブデスクトップ化 + `El::virtual_rows`**:
     - `FridayUiState` を `Box<dyn FridayBackend>` へ抽象化（本番は `RealBackend`、ヘッドレス `--scene` / テストは `MockBackend`）。
     - File Search リストを Rune `El::virtual_rows` で仮想化し、大量ヒット時も可視行のみレイアウト。
     - `friday-app` に `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`、`rune::single_instance`、`rune::Tray`（`:(` アイコン＋日本語メニュー）、グローバルホットキー（`Alt+Space` / `Alt+F` / `Alt+C` / `Alt+S`）、`App::keep_running()`、`tool_window(true)`、Esc/フォーカス喪失時の非表示化＋`K32EmptyWorkingSet` を統合。

## DEC-0008: Phase 4 — 透明サーフェスの描画停止とイベント駆動の常駐

- **日付** 2026-12-01
- **背景** Windows の透明 DirectComposition サーフェスに対して、Rune の動画レイヤーが 2 秒後に不透明化を要求し、`rebind_alpha` の `Ok(false)` のたびに次のフレームを要求していた。
- **決定** Rune 本体のライブラリを MIT ライセンス付きで `vendor/rune` に固定し、Cargo の Git ソースパッチとして適用する。透明サーフェスは現在のアルファ形式を維持する。不透明ウィンドウの動画レイヤー用遷移と VRR ガードを維持し、適用できなかった遷移は新しいサーフェスの設定まで再試行を抑止する。
- **常駐方針** `WM_CLIPBOARDUPDATE` で受信し、クリップボードを開けない間だけ有限回再試行する。起動トリムは 2.5 秒経過・インデックス準備済み・実 HWND 非表示を条件とし、以降の非表示時トリムは 15 秒間隔で制限する。評価には Private WS、Private Commit、復帰時ページフォールトを併記する。

## DEC-0009: `rust-anything` による C# 挙動検証方針と 3 エージェントクロス監査

- **日付**: 2026-12-01
- **背景**: 元プロジェクト `C:\Users\hru00\Desktop\Project\Friday`（.NET 10 / C# + WinUI 3 + Rust `search/`）の挙動を `rust-anything` v5.1.0 でどこまで機械的に検証・移植できるか調査し、`fridayrune` の劣っている点を洗い出して修正・改善する要求を受領。
- **検証結果（`rust-anything` v5.1.0 の C# 適用範囲と限界）**:
  - **ドライバ生成の 3 制約**: (1) `Driver.csproj` が `<ImplicitUsings>disable</ImplicitUsings>` を固定出力するため `Directory.Build.props` の暗黙 `using` が失敗、(2) `<ProjectReference>`（`Friday.Search.Interop`）を引き継がない、(3) `<TargetFramework>net10.0</TargetFramework>` 固定のため WinRT (`StoreAppProvider`) がコンパイル不可。元リポジトリ保護（DEC-0002）を厳守しつつ `tmp/friday-ra` の隔離コピー上で `GlobalUsings.cs`・Interop ソース同梱・WinRT 最小スタブにより解消し、Windows GNU + MinGW + .NET 10 環境で `record` → `build` → `diff` → `gate` の完走を実証。
  - **C# シグネチャの境界**: `out`/`ref`（`TryEvaluate`, `TryConvert`, `TryParse`）、C# `enum`（`CycleMode`, `EscapeInput`, `ColorFormat`, `SearchEngine` 等）、タプル、`DateOnly`/`DateTimeOffset`、引数付きレコード、WinUI/Win32 UI 層は `rust-anything` 側で自動ブリッジ不可。
  - **採用方針**: 純粋 `public static` 関数群は `rust-anything` の記録＋ゲート（緩和なし・`known-diffs.jsonl` なし）で厳密一致を実証し、`out`/`enum`/状態付きロジックは `Friday.Core.Tests` の xUnit テストケースを直接 Rust テストへ移植して二重保証する。
- **3 エージェントクロス監査**: Gemini 4 Neon / Codex (`gpt-6.2-sol`, High) / Claude Opus (`claude-opus-5-5`, High) の 3 者で `rust-anything` ゲート再検証（6 ユニット 3,325/3,325 一致＋追加記録 2 ユニット 951 件）、`port.rs` と本番クレート間のドリフト検査、セキュリティ・データ互換・UI/UX クロスレビューを実施し、特定した Critical / High 項目をすべて修正・再検証した。

## DEC-0010: Phase 6 — 中長期パリティ完全化と独立遅延ウィンドウ・実リソース最適化アーキテクチャ

- **日付**: 2026-12-02
- **背景**: 3 エージェント監査の残余（Medium / Low 項目・中長期ネイティブ機能）をすべて解消すると同時に、稼働中プロセスで確認されていた実 Private Commit・GPU VRAM・連続検索/スクロール時の CPU/GPU 負荷を、`K32EmptyWorkingSet` 頼みではない構造レベルで根本削減する。
- **決定**:
  1. **トレイ待機 `.windowless()` ＋ 二次ウィンドウ遅延生成 (`rune::open_window`)**: Settings / Notes / Tile Launcher / Window Switcher を起動時に事前登録せず、UI スレッド単一の `SharedBackendHub` (`Rc<RefCell<RealBackend>>` + 固定スロット `HashMap<FridayWindowKind, Waker>`) を共有する独立ネイティブウィンドウとしてオンデマンド生成・閉鎖時 `release_gpu_when_closed()` 解放する。さらに不透明な Settings / Notes は `RenderPreference::CpuFirst(CpuFallback::Only)` とし GPU VRAM 消費を 0 B とする。Notes ウィンドウの HWND は `register_pasteable_own_window()` に登録し、パレットからの貼り付け先として認識する。
  2. **検索・UI・描画パイプラインの構造最適化**:
     - `friday-search`: `PackedAlias` 12 バイト化、`DirTable` / `FlatDirPaths` 連続アリーナ化、スナップショットロード後の `shrink_to_fit()`。
     - `friday-ui`: Launcher / File Search / Clipboard / Snippets / Tasks 全リストを `El::virtual_rows` 化＋行記述子キャッシュ。`FridayUiState::for_window` で二次ウィンドウ起動時の不要な初期検索を抑止。
     - `friday-core` / `friday-backend` / `friday-ui`: 非同期プレビュー完了通知を `poll_preview_ready()` として `poll_background()` から分離し、プレビュー完了時に全索引再検索が走る不具合を根絶。
     - `friday-ui-glass`: スロット別 `set_scissor_rect` カリング＋ミップ段数 6→5 でピクセルシェーダー負荷と VRAM を削減。
     - `friday-backend`: `Lookup` / `Thumbnails` / `RawInput` を使用時・有効時のみ起動し、非表示時 `release_idle_caches()` で一時キャッシュを解放・アイコンキャッシュを 64 件へ縮小。
  3. **中長期ネイティブ機能パリティ**:
     - モニター別 DPI (`GetDpiForMonitor`) ＋ `DWMWA_EXTENDED_FRAME_BOUNDS` 補正＋ 64 件 LRU `WindowActionMemory` サイクル/復元。
     - Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) による AI CLI プロセスツリー確実終了。
     - WIC/Shell 実画像プレビュー（ファイル・クリップボード BLOB/ファイル両対応）＋ `PrintWindow(PW_RENDERFULLCONTENT)` ライブウィンドウサムネイル。
     - イベント駆動 Win32 Raw Input（アイドル時 0% CPU）による `Ctrl×2` タイルランチャー起動＆グローバルスニペットキーワード展開。
     - Quicklinks / Custom Commands / Snippets CRUD、ロールバック付き設定バックアップインポート、全 9 ホットキーレコーダー、Notes ライブ Markdown 装飾ショートカット、Tile Launcher 編集・移動・タブ管理 UI。

## DEC-0011: Phase 7 — パレット配置記憶・フォルダ掘り下げ・ADR-0170 デスクトップダブルクリック・検索省エネ精度向上・`content:` 非同期化＆全面スケルトン UI・設定/タイル UI 刷新

- **日付**: 2026-12-02
- **背景**: 実機確認で挙がった UX・品質要件（パレット中央上部配置とドラッグ位置記憶、ランチャー `→` フォルダ展開、検索エンジン省エネ化＋精度向上、設定 UI のテーマ/スライダー/ホットキー操作性改善、タイルランチャー全面改修＋安全なデスクトップダブルクリック起動、`content:` 検索時のフリーズ・クラッシュ解消、全ロード場面の実画面準拠スケルトン UI）を一括で解消する。
- **決定**:
  1. **パレット配置と位置記憶 (`friday-core/placement.rs`, `friday-backend/storage.rs`, `friday-app/main.rs`)**: 既定位置をアクティブカーソルモニターの水平中央・作業領域上端 18%（Tinycast / Raycast / 旧 Friday ADR-0012 準拠）とし、低い画面では展開高さが切れないよう自動引き上げ。ドラッグ移動時はモニターデバイス名ごとの相対 DIP 座標を `%LOCALAPPDATA%\Friday\palette-positions.json` へアトミック保存し（Home 吸着で上書き解除、44 DIP 可視判定で画面外復帰防止）、設定 › 一般の「パレット位置をリセット」で即座に既定へ戻す。
  2. **通常パレット `→` フォルダ展開＆パンくず (`friday-ui`, `friday-backend`)**: Launcher / File Search 双方で末尾キャレット時の `→`（および `Tab`）で選択フォルダへ入り、`←`（先頭キャレット）・`Shift+Tab`・空欄 `Backspace`・`Esc` で 1 段ずつ戻って最上位から元のランチャー検索語・選択状態へ復帰する。未索引フォルダも実ディレクトリ走査へフォールバックし、ヘッダーにクリック可能な階層パンくずを表示する。
  3. **デスクトップダブルクリック起動（ADR-0170 厳格準拠・`WH_MOUSE_LL` 禁止、`friday-backend/raw_input.rs`）**: ウイルス対策ソフト誤検知の要因となる `WH_MOUSE_LL` グローバルフックを一切使わず、既存の Raw Input メッセージスレッドへマウス Raw Input（`RIDEV_INPUTSINK`）を設定連動で登録・解除。移動・ホイール・解放は固定スタックバッファで即座に読み捨て、主ボタン押下（`SM_SWAPBUTTON` 対応・タッチパッド `hDevice == 0` 許容・負座標符号拡張・32 bit 時刻ラップ対応）のみ判定し、アイコン上除外を単一実行 UI Automation (`IUIAutomation::ElementFromPoint`) で非同期検証してクリック座標付近へタイルランチャーを開く。
  4. **検索エンジン省エネ化＆精度向上 (`friday-search`)**: 数字 `0..9`・非 ASCII（日本語漢字/かな）の `char_bit` に決定的 Bloom ビットを追加して文字列非参照で 90%+ を足切り、SIMD `memchr::memchr2` でパス走査を高速化、`shared_quality`/`shared_words` を 4B センチネル圧縮、8,192 件未満（ランチャー等）は単一スレッド経路で Rayon 起床を抑止、複数語クエリに `TopCandidates` 足切りを追加。さらにファイル名幹・語境界一致（例: `readme` → `readme.md`）をセル内加点して検索精度を向上。
  5. **`content:` フリーズ＆クラッシュ根絶＋全ロード画面スケルトン UI (`friday-search`, `friday-backend`, `friday-ui`)**:
     - `RealBackend::search_files` の `content:` 検索を `CancellableLookup`（`AtomicU64` エポック即時中断・最大 4 並列リーダー・サイズクランプ）で完全非同期化し、即時 `SearchStatus::LoadingContent` を返却。
     - Unicode 小文字化バイト長変化（`İ`, `K` 等）で境界外スライスを起こし得たハイライト処理を `find_utf8_byte_matches` ＋ UI 側 `is_char_boundary` ガードで根絶。
     - ファイル検索（本文検索・フォルダ読込）・非同期プレビュー（`PreviewContent::Loading`）・ランチャー初回索引・AI 初回トークン待ちの全ロード画面に、実画面レイアウト準拠のシマー・スケルトン UI を適用。
  6. **設定 UI・タイルランチャー全面改修 (`friday-ui`)**:
     - 設定: ミニウィンドウ付きテーマカード、適用中表示付き配色カード、ドラッグ＋クリック対応アクリル/輝度スライダー、リアルタイム修飾キー表示＋プリセット＋ワンクリック解除/既定復元付きホットキーレコーダー。
     - タイルランチャー（DESIGN §10 準拠）: ホバー名切替ロゴ＋赤頭画鋲＋`⋯` メニュー＋ブラウザ型タブ（最大 64 タブ、`✕` 重ね表示、`<`/`>` 送り）＋枠線なし 32px アイコン格子＋下端固定 `Ctrl+F` 検索＋窓内グラスダイアログ。マスの大きさ（小・標準・大）は「マスの数と大きさ」ダイアログへ統合し即時反映（登録済みが欠ける縮小は拒否）、`Delete` はキャンセル既定の確認ダイアログ、成功メッセージは出さずエラーのみ画面下フローティング表示、新規タブ（`Ctrl+T`）は設定の既定サイズに従い `Ctrl+,` でタイル設定を開く。

## DEC-0012: GitHub Releases 自動更新・OSS 公開・タイルランチャー起動修正と旧 Friday 完全パリティ

- **日付**: 2026-12-02
- **背景**: ユーザー要望（ファイル検索/フォルダ展開時の右ペインを同じ大きさに、タイルランチャーが起動しない、タイルの窓サイズ・UI・仕様を旧 Friday と同一に、通常パレットで `content:`、GitHub を見に行くアップデート機構、OSS 公開）。
- **決定**:
  1. **リポジトリ公開と MIT ライセンス**: ユーザー承認のもと `Crowlxy/FridayRune` を公開し、`LICENSE`（MIT、`Cargo.toml` の `license = "MIT"` と一致）と `README.md` を追加。履歴に秘密情報が無いことを公開前に確認。
  2. **更新機構（ADR-0031 移植、フィード = GitHub Releases）**: `releases/latest` のタグ `vX.Y.Z` と `CARGO_PKG_VERSION` を semver 比較し、資産 `release.json`（C# `ReleaseManifest` 互換、`cargo run -p friday-backend --example make_release_manifest -- <exe> <ver>` で生成）と `friday.exe` を取得。サイズ・SHA-256 検証後に `%LOCALAPPDATA%\Programs\FridayRune\app-X.Y.Z\` へ確定し（旧 C# 版の `Programs\Friday` と衝突回避）、再起動で `--after-update <pid>` 引き継ぎ。起動 30 秒後と 4 時間おきに確認（`update.checkAutomatically`）。HTTPS は WinHTTP。匿名アクセス失敗時のみ環境変数 / Git Credential Manager のトークンで再試行（リダイレクト先には Authorization を送らない）。
  3. **右ペイン**: 旧 Friday `PreviewStage` と同じく幅に対し常に 16:9 の枠へ統一（ファイル・フォルダ見本・本文・読み込み中）。選べる行が無い状態は C# どおり右ペインを畳む。
  4. **通常パレットの `content:`**: C# `IsContentSearch` と同じくランチャーのまま File Search の非同期本文検索（種類すべて・範囲なし）へ振り分け、計算/色カード・AI へ Tab を出さない。
  5. **タイルランチャー**: 起動しない原因はフォーカス喪失で即閉じる処理（C# はポインター離脱 150 ms で隠す）、前面化の欠如、同一ウィンドウキーの非同期破棄衝突、Rune 既定最小サイズ。全入口を共通経路に統一し、窓サイズは `TileGridSizing` 移植（rust-anything `tiles-rs` 1,718/1,718）でマス数から算出。UI・文言・メニュー・検索・タブ操作を `TileWindow.xaml(.cs)` / `Theme.xaml` に合わせた。
  6. **監査体制**: 機能は Codex が rust-anything（`update-core-rs` 1,538、`audit-functional-rs` 1,334、`audit-pointer-rs` 728 全一致）で、UI/UX は Opus 5.5 が PNG 目視で監査し、劣る点が無くなるまで修正を反復。
  7. **第 2 ラウンド（v0.2.0 確定分）**: フォルダ一覧の自然順は C# `CurrentCultureIgnoreCase`（.NET 5+ は Windows の `icu.dll`）と同じ ICU 照合器で比較（`culture_order.rs`、無い環境は小文字比較へフォールバック）。「タブを追加」は C# `PageNameAsync` と同じ名前入力ダイアログ、空きマスは OS のファイル/フォルダ選択、選択枠はキー操作後のみ（WinUI `FocusState.Keyboard`）、ブラウザからのドロップは `UniformResourceLocatorW` / `UniformResourceLocator` / 単一 http(s) URL の `CF_UNICODETEXT` を受理しファイルを優先。「変更履歴」は同梱 CHANGELOG ではなく GitHub のリリースページを開く（意図的な差異）。
  8. **v0.2.1**: タイルの窓は移動だけでは大きさ・位置を変えない（C# と同じ）。大きさの再計算は辺のドラッグ・DPI 変更・タブ/グリッド変更時だけ。ホイールでのタブ切り替えと Ctrl+ホイールでの大きさ変更は C# `Root_PointerWheelChanged` に合わせた。

## DEC-0013 — ウィンドウ切り替えの再表示と前面化

- **日付** 2026-12-03
- Rune の `release_gpu_when_closed` は非表示時に HWND も破棄する。繰り返し開くたびに再作成するのを避けるため、C# 版と同じく切り替え窓の HWND を保持する。Rune のレンダラーも保持し、DWM サムネイル・一覧・画像キャッシュは非表示時に解放する
- 切り替え中は通常のホットキーを一時解除し、切り替え用の 2 つを登録したままにする。確定時は DWM サムネイルを解除し、非表示の後に対象窓の前面化を再試行する
- パレットの切り替えには C# のコマンド ID `friday:switch-windows` を用い、以前の Rust ID のお気に入りと使用実績を読み込み時に統合する

## DEC-0014 — ウィンドウ管理テストを C# の値へ更新

- **日付** 2026-12-03
- 旧 Rust の文言・既定値・カード数を前提にしていたテストを C# の値へ更新した（検査内容は弱めていない）: 設定行「順次切り替え」、`gap` 既定 0、配置コマンドは `ALL_WINDOW_COMMANDS` 全 33 件のホットキー行、切り替え画面は最初の選択が 1 つ前の窓
- IME の数字テストは絞り込み欄を表示した状態（`searching`）で欄へフォーカスしてから `Ime::Commit` を送る。畳んだヘッダー（高さ 0・不透明度 0）の欄は Rune がフォーカスを与えないため。畳んだ間の数字キー・文字は `handle_key` 経路が処理する

## DEC-0015 — メモの C# 互換性

- **日付** 2026-12-03
- 本文を UTF-8 の Markdown として扱い、窓の状態は旧版と同じ `notes-window.json` に保存する。読込時の更新時刻とサイズを保存直前に照合する。同じ時刻とサイズでも本文が違えば、元ファイルを残して `名前 (Friday).md` に保存する。
- 書き込みは一時ファイルを同じディレクトリで置き換える。非 UTF-8 ファイルは一覧に載せ、開くと理由を表示する。編集中の本文は保持する。
- 本文は Rune のテキスト入力上で書式と検索結果を描画する。短い窓ではノート一覧を上に寄せ、窓内でスクロールさせる。C# WinUI との差分は [NOTES_PARITY.md](NOTES_PARITY.md) を参照。
- 設定に `notes` セクションが無い新規プロファイルでは「有効だったか」を無効として扱い、トグルを入れた時にフォルダ読込・コマンド登録を行う（`notify_settings_changed`）。空のフォルダでは C# と同じく空状態を出す。Rust はキーボードフォーカスを「新しいノート」に置く（WinUI 側の既定フォーカス先は未確認）。
- メモの Markdown は Rune の単一テキスト入力上のスタイル表示に留める（NOTES_PARITY 6.12 の `different`）。チェックボックスのクリックや本文からのリンクを開く操作は、表示と元の文字範囲を結ぶ領域が必要なため今回は見送り、Ctrl+Enter でのタスク切替で代替する。

## DEC-0016: メインパネル（パレット）挙動を C# MainWindow に合わせる

- **日付**: 2026-12-03
- **背景**: ユーザー指示「メインパネルを C# MainWindow と同じ挙動に」。差分と状態は `migration/MAIN_PANEL_PARITY.md`。
- **決定**:
  1. **縮小は即時（P5）**: DEC-0006 でユーザーが求めたのは 64→475 の展開のばねだけ。縮小にもばねを掛けていたのは実装側の判断だったので、C# `UpdateShape`（`ResizeToPanel(animate: !collapsed && IsVisible)`）に合わせて縮小と非表示中の形の変化は即時にした。
  2. **PageUp/PageDown/Home/End（K8）**: C# は検索欄に任せ、一覧を動かさない。Rust 独自の一覧ジャンプ（dc9cca1）にユーザー承認の記録が無いので、C# に合わせて削除した。
  3. **残す差異**: Tab の「AI に聞く」ピル（DEC-0005）と、表示直後 200 ms のフォーカス喪失猶予（Win32 で前面化が確定する前の一時的な通知で閉じないため）。
  4. **H5（AI ホットキーの選択文字読み取り）は未対応**: AI Actions 機能と選択文字の読み取りが未移植なので、AI Actions の移植と一緒に行う。

## DEC-0017: タイルランチャー パリティ第 3 ラウンド（TILES_PARITY 全行確定）

- **日付**: 2026-12-03
- **背景**: `migration/TILES_PARITY.md` の未着手行（ドラッグ入れ替え、キー、検索、タブ列、メニュー、読み取り専用、見た目）を C# `TileWindow.xaml(.cs)` / `Friday.Core/Tiles` に合わせて閉じる。
- **決定**:
  1. **ドラッグ**: OS のドラッグ＆ドロップは使わず Rune の `on_drag` で窓の中だけを扱う（C# も `FridayTile` の印だけで中身を持たせず、外へ落としても何も起きない）。6 DIP で開始、`TileBoard.Swap` で入れ替え、タブ上 500 ms で切り替え。
  2. **キー**: Rust 独自の F2 / Ctrl+E / Ctrl+T / Ctrl+矢印 / Tab 切り替え / 中クリックを撤去。Esc は検索→窓を隠す。マスのキー（矢印・Enter・Space・Delete）は他の部品にフォーカスがある間は渡さない。
  3. **読み取り専用**: `tiles.json` が存在して読めないとき `FridayBackend::tiles_read_only` が真になり、C# の文言を開くたびにステータスバーへ出し、全編集操作を無効にする。
  4. **Web マスのアイコン**: C# `BrowserIcon` と同じく開くブラウザの実行ファイルのアイコン（設定のブラウザが無いときは既定へ切り替えずグリフ）。
  5. **意図的差分**: フォーカス表示は Rune にシステムのフォーカス矩形が無いため、キーボード操作時のみのアクセントリングで代替（F3）。

## DEC-0018: タイルランチャー パリティ第 4 ラウンド（保存結果の扱いと通知）

- **日付**: 2026-12-03
- **背景**: 第 3 ラウンドで全行を「済」にしたが、C# `TileWindow.xaml.cs` と突き合わせると、保存失敗が画面に出ない・C# に無い完了通知が出る・タブのキー操作が無い、などの差が残っていた。
- **決定**:
  1. `FridayBackend::notify_tiles_changed` は `Result<(), String>` を返す（`notify_settings_changed` と同じ形）。UI は `FridayUiState::commit_tiles` 1 か所で結果を扱い、成功ならステータスバーを消し（C# `SetStatus("")`）、失敗なら C# の文言を出す。バックエンドは失敗時にディスクの内容へ戻す。
  2. タイルの起動は `run_action` を通さず `backend.execute("open")` を直接呼ぶ。`run_action` はパレット向けの完了通知を出すため。
  3. 「タブは 64 個まで」「最後のタブは削除できません」の通知は UI から届かないので、保護として残す（TILES_PARITY の意図的差分に記載）。

## DEC-0019: パリティ監査（SUMMARY.md）の修正方針と、Acrylic → Liquid Glass の範囲

- **日付**: 2026-12-03
- **背景**: ユーザー指示「`tmp/parity-audit/reports/SUMMARY.md` を順番に修正。fridayrune の性能を落とすなら保留」「C# 版の Acrylic 部は Rune 版では Liquid Glass に」。DEC-0005 で Liquid Glass は一度不採用になっているため、今回の指示で変える範囲を記録する。
- **決定**:
  1. **窓の中の Acrylic（C# `MenuGlassBrush` / `FloatSurfaceBrush` / `DialogSurfaceBrush`）→ Liquid Glass**: GPU 描画の窓（パレット・タイル）では `friday-ui-glass` で描く。メニューと確認ダイアログは新しい `Glass::Menu`（THICK の光学、濃い曇り 0.62/0.58）。C# が「後ろのマスの文字が透けて読みにくい」ためにメニューを濃い Acrylic にした（ADR-0056 / ADR-0175）のと同じ理由。対象: タイルのメニュー・ダイアログ、パレットのポップオーバー（`popover_shell`）、引数の候補、確認ダイアログ。Quick Look は従来の THICK のまま。
  2. **保留: 窓そのものの背景（パレット・Notes・タイル・切り替え）の Acrylic**: Liquid Glass にするにはデスクトップの取り込み（DEC-0005 で廃止した DXGI Desktop Duplication）が必要で、メモリと CPU が増える。性能を落とすため保留し、Windows 11 ネイティブ Acrylic のまま。
  3. **保留: Notes の浮いた部品（操作バー・検索・一覧・見出しメニュー・ごみ箱の確認・HUD）の Liquid Glass**: Notes は DEC-0010 で VRAM 0 B の CPU 描画にしている。CPU 描画では glass の effect が何も描かず、編集中の文字が透けていた（スクショの不具合）。GPU に戻すと VRAM を使うため、C# が Acrylic を描けないときの `FloatAcrylicFallbackColor` と同じく不透明な面（`menu_surface`）にした。
  4. **保留・ブロック**: H11（ChatGPT OAuth / Microsoft 365 Copilot）は利用者の資格情報と外部サービスが要り、ここで検証できない。M14 の OCR は常駐負荷が増えるため保留。M26 は推論だけなので確認できるまで変更しない。
  5. **性能の確認**: 起動経路・待機中 CPU・常駐スレッド・1 打鍵あたりの検索時間を増やす変更は保留にする。H1 で増えた常駐スレッドは `ReadDirectoryChangesW` で待つだけ（待機中 CPU 0、スタック 64 KB）。

## DEC-0020: バックアップを C# 形式（ADR-0065）に揃える（監査 H2/H3/H4・M28）

- **形式**: C# と同じ `.fridaybackup`（`format: 1`）。C# と Rust の間でそのまま読み書きできる。Friday (Rust) だけの `tiles`（タブ一覧）を足すが、C# は無視する。v0.2.2 の `friday-backup-v1` も読める。
- **書き出し**: 区分（設定・Quicklinks・Commands・スニペット・ノート・使用実績・タイル）を選び、保存ダイアログで場所を決める。設定は `BackupSettingsCoverage` が運ぶ項目だけ（ノートのフォルダ・サインイン時の起動・CLI のパスなど PC ごとの項目は入れない）。
- **読み込みは足すだけ**: 今ある Quicklinks・Commands・スニペット・ノート・タブは消さない。同じものは足さず、ID・キーワード・題名がかぶると C# と同じ規則で付け替える。読み込む前の状態を `%LOCALAPPDATA%\Friday\backups\読み込み前-*.fridaybackup` に残す（最新 5 つ）。残せなければ何もしない。
- **使用実績・学習**は動いている検索エンジンが終了時に上書きするため、`*.pending.json` に置いて次の起動で入れ替える（C# `BackupUsagePending`）。
- **H4**: 読めない `usage.json` / `learning.json` は `.unreadable` に退けて空から始める。退けられなければこの起動中は保存しない。`null` や ID が空の行は捨てる。読み取りは 100 ms 間隔で 5 回まで試す。
- **性能**: 常駐する処理・起動時の処理は増えない（起動時は pending ファイルの有無を見るだけ）。ダイアログは作業スレッドで開く。
- v0.2.2 の置き換え型読み込み（ジャーナル付き）は削除。ただし残ったジャーナルを起動時に巻き戻す処理は残す。

## DEC-0021: 監査 H5〜H9 の実装範囲と C# との差

- **日付**: 2026-12-03
- **H5（画像のクリップ）**: コピー・貼り付けは C# と同じく PNG（登録形式 "PNG"）と CF_DIB の両方をクリップボードに置く。書式なし貼り付けは画像では行わない。
- **H6（`{clipboard}`）**: 今のクリップボードを先に、続けて履歴のテキスト（新しい順に最大 50 件）を候補にする。履歴を読むのは、そのスニペットが `{clipboard}` を使うときだけ。
- **H7（アプリ）**:
  1. Store アプリは WinRT ではなく `shell:AppsFolder` の列挙で取る（AUMID が `Family_hash!App` の形のものだけ）。起動後に作業スレッドで 1 回だけ読み、終わったら一覧に足す。
  2. 列挙は短命の子プロセス（`friday.exe --friday-list-store-apps`）で行う。同じプロセスで列挙すると、読み込まれたシェル拡張が常駐中ずっと残り、トレイ常駐時の private commit が +約 4 MiB、ハンドル +160、スレッド +4 増えた（v0.2.2 との A/B で確認）。子プロセスにすると v0.2.2 と同じ水準に戻る。子が起動できないときだけ同じプロセスで列挙する。
  3. デスクトップは深さ 1 だけ見る。`.url` もアプリとして出す。
  4. **未対応**: C# `ShortcutReader.Classify` の「フォルダ・文書を指す `.lnk` はフォルダ／ファイルとして出す」は未実装（すべてアプリ扱い）。
- **H8（設定画面の見本の置き換え）**:
  1. クリップボード: `defaultAction`（`Paste` / `Copy` / `PastePlainText`。C# と同じ文字列）、`maxItems`（選択肢は C# と同じ 100 / 500 / 1,000 / 5,000、読むときは 100〜10,000 に丸める）、除外アプリ・除外ウィンドウの一覧。
  2. 検索アクション: `fallbacks.order` / `disabled` を一覧の上下ボタンとスイッチで編集。ブラウザは `StartMenuInternet` に登録されたものから選ぶ。登録されたブラウザの一覧は 1 回の起動につき 1 回だけ読む（設定画面の再描画のたびにレジストリを読まないため）。Friday の起動中に入れたブラウザは再起動後に出る（C# は開くたびに読み直す）。既定（Windows の既定）に戻したときは C# と同じくキーを書かない（`WhenWritingNull`）。
  3. アプリ: `applications.hidden` / `aliases`。隠したアプリはランチャーから外し、別名は検索語に足す。設定の一覧は仮想化していない（400 件で 1 回の描画 12.6 ms、release）。**未対応**: C# `LauncherHits` の「登録フォルダの `.lnk` のうち隠したアプリと同じものも外す」。
  4. `snippets.showInLauncher` は M4 と一緒に扱う。画像の文字検索（`searchTextInImages`）は M14 の OCR と一緒に保留。
- **H9（共有定義）**:
  1. `sharedDefinitionFiles` を、`loadSharedDefinitions` が有効なときに読む。1 件ずつ読み、読めない件は理由を残して飛ばす。Command の ID は `cmd:shared:<書かれたパス>:<名前>`、スニペットは C# `SharedId`（大文字にした完全パスと UTF-16 の長さ、ファイル内の ID の SHA-256）。
  2. 共有の Command は、初回と内容が変わったときに確認する。承認は `%LOCALAPPDATA%\Friday\approved-commands.json` に `{"approved": {ID: SHA-256(file \0 args \0 workingDirectory)}}` で残す（C# `CommandApprovalStore` と同じ形）。
  3. 共有スニペットは検索・プレビュー・展開・キーワード入力に加わる。個人の ID・キーワードが優先（個人と同じキーワードの共有スニペットはキーワードで展開しない）。設定の「スニペット」で編集できるのは個人のものだけ。
  4. 共有フォルダは遅いことがあるため、C# と同じく作業スレッドで読む。読み終わるまでは共有の項目を出さない。

## DEC-0022: 監査 H10（AI Actions）の実装

- **日付**: 2026-12-03
- **範囲**: C# `MainWindow.AiActions` / `Friday.Core.Ai.AiActions`（ADR-0081）を移植。7 つの操作（要約・校正・丁寧な文章へ書き換え・翻訳・説明・メールの返信を作る・自由に聞く）、指示文（C# と同じ文）、上限 32,000（UTF-16 の単位で数える）、確認表示（前後 600 単位、サロゲートペアを分けない）。
- **流れ**: AI Actions のホットキー → 前面の選択文字を読む → AI 画面に操作の一覧（↑↓・Enter）→ 送る文と送り先を見せる → Enter で送る → Ctrl+Enter で選択していた場所へ置き換えて貼り付け。Esc は「確認 → 一覧 → 通常の Esc」の順に戻る。一覧と確認の間は入力欄に打てない（自由に聞くの質問だけ打てる）。クリップボード履歴の「AI で…」は答えをコピーするだけで貼り付けない（C# `CanReplaceSelection`）。
- **選択の読み取り**:
  1. UI Automation（C# と同じ: フォーカス中の要素が前面の窓と同じプロセスで、パスワード欄でないとき TextPattern の選択を読む）。
  2. 短命の子プロセス（`friday.exe --friday-read-selection <hwnd> <ms>`）で読み、400 ms（C# `QueryTimeout` × 2）を過ぎたら子を終わらせる。UI Automation のクライアントは読み込むと常駐中ずっと残るため（DEC-0021 の Store アプリと同じ理由）。往復は約 40 ms（実測）。UI スレッドは待たず、読み終えてからパレットを出す（先に出すと Friday にフォーカスが移り、選択を読めない）。
  3. **未対応**: Friday 自身の Notes の窓の選択は読まない（Rust の Notes に TextPattern が無く、UI スレッドで答える提供側を UI スレッドが待つことになるため）。「選択中の文字を読めませんでした」になる。
- **置き換え**: 読んだ窓とプロセスが、表示時に覚えた貼り付け先と同じで、窓がまだあるときだけ貼り付ける。それ以外は答えをコピーして「貼り付け先が変わったため、答えをコピーしました」。貼り付けはスニペットと同じ経路（Friday の履歴に入れない）。
- **送り先**: 既定の AI。無効・未導入なら C# の文言で知らせて送らない。ChatGPT / Microsoft 365 Copilot / Gemini はブラウザに回すしかない（H11）ため使わない（ブラウザへの引き渡しは選択文字をクリップボードへ写すので、AI Actions では避ける）。
- **性能**: 常駐時に増えるものは無い（読み取りは押したときの子プロセスだけ）。会話に表示する質問は確認表示と同じ前後 600 単位だけ並べる（32,000 字の全文を毎フレーム組まない）。

## DEC-0023: 監査 M1〜M12 の実装と保留

- **日付**: 2026-12-03
- **M1**: Windows の設定ページは C# の 66 ページの表（キー・題名・別名）をそのまま持つ。URI は `ms-settings:{キー}`。
- **M2**: 一致の強調は C# `MatchHighlight` と同じ（語ごとの一致を最大 32 個、無ければ単語の先頭を優先して順に拾う）。UTF-16 で計算して UTF-8 のバイト位置へ直す。
- **M4**: `snippets.showInLauncher`（既定 true）でスニペットをランチャーに出す。題名は「名前 (キーワード)」、共有なら「（共有）」を付ける。
- **M5**: `{selection}` は、パレットを出す前に前面の欄の選択を UI Automation で読み始める（このプロセス内）。`{selection}` を使うスニペットがあるときだけ読む。展開時に最大 200 ms 待つ。スニペット画面に「編集」「複製」（共有のみ）「作成」、ランチャーに「スニペットを作成」。
- **M6**:
  1. 引数を尋ねるスニペットのキーワードは、Raw Input のスレッドから UI へ知らせ、スニペット画面でそのスニペットを選んで最初の引数の欄へ移る。貼り付けるときは、キーワードを打った窓と同じならキーワードの字数だけ Backspace を送ってから貼る（C# `TakePendingKeyword`）。パレットを閉じたら忘れる。C# の F24 経由の前面取得は使わず、既存のホットキーと同じ前面化の経路を使う。
  2. IME が変換中（開いていてネイティブ入力）のときは展開しない。フォーカスのある欄のスレッドの IME に問い合わせる（上限 100 ms）。
  3. **実装済み**: スニペット編集の「挿入時に通知する」（`showConfirmation`）がオンなら、キーワード展開の成功後に「「{name}」を展開しました」をカーソルのある画面の下中央に 1.5 秒表示する。フォーカスを取らない Rune オーバーレイを `release_gpu_when_hidden` で登録し、初回の表示まで窓や GPU サーフェスを作らない。
  4. **保留**: UI Automation によるパスワード欄の判定（ES_PASSWORD の Edit だけ判定）。展開のたびに UI Automation を読むと、このプロセスに UI Automation のクライアントが常駐する（DEC-0022 と同じ理由）。
- **M7**: Alt+Enter（クリップボード）の「開いたまま貼り付け」が成功したら、ホストに前面の取り戻しを頼む（既存の `begin_paste_in_place`）。
- **M8**: タスクの完了切替は失敗を `Err` で返し、HUD に赤で出す（`toggle_task_completed` を `Result<bool, String>` に変更）。
- **M9**: ファイル検索で「ゴミ箱へ移動」したパスを覚え（最大 1,024 件）、索引がまだ返す間は隠す。存在確認は覚えたパスに当たった行だけ。元に戻されて存在すれば忘れて出す（C# `PendingDeletions`）。C# の「再走査が終わったら忘れる」は省略（件数の上限で足りる）。
- **M10**: 引数の候補を一覧から選んだら閉じる。欄の文字が選んだ値と違ってくれば再び開く（C# `OpensChoicesOnEdit`）。
- **M11**: 設定の検索で区画の名前（「機能」など）に当たったら、その区画の分類をすべて出す。
- **M12**: `\?\C:\…`（拡張形式）のパスを受け付ける。`?` はこの接頭辞の中だけ許す。

## DEC-0024: 監査 M13〜M21 の実装

- **日付**: 2026-12-03
- **M6 追記**: 引数を持つスニペットは、足りない引数が無くてもキーワードからパレットで尋ねる（C# `Arguments(...).Count > 0`）。パレットが 300 ms 以内に前面に出られなければ閉じ、覚えたキーワードを忘れる（C# `ShowPromptPalette`。打った引数が元のアプリへ入り、あとの Backspace が別の字を消すのを防ぐ）。
- **M13**: エクスプローラーでコピーしたファイル（`CF_HDROP`、UTF-16 の一覧のみ）を 1 件ずつ履歴に入れる（最大 32 件、存在するもの、`%TEMP%` などの一時フォルダは除く）。同じパスは先頭へ上げる。行はファイル名、コピー・貼り付けはファイルそのもの、書式なしはパス。「エクスプローラーで表示」「開く」「パスをコピー」。ファイルが消えていれば「ファイルが移動または削除されています」。種類に「メールアドレス」を追加。
- **M14**: 検索は読み込んだ 500 件で足りなければ、データベースの残りを LIKE で探して後ろに足す（合わせて最大 200 件、C# `SearchLimit`）。見つかった古い項目もプレビュー・貼り付け・ピン・削除できる。FTS5 の索引は作らない（索引の作成と保持がメモリと起動を重くするため。数千件の LIKE は数 ms）。OCR は引き続き保留。
- **M15**: 種類の判定を C# `TextClassifier` に合わせた（2,048 字まで、色、空白入りは文章、`scheme://`（大文字可）、`mailto:`、アドレス、よくある TLD の素のドメイン、`www.`）。
- **M16**: 使った項目を先頭へ上げる（ピンは動かさない）。Friday がコピーしたパス・名前・計算結果・答え・ファイルは履歴に入れる（元のアプリ「Friday」）。展開したスニペットのコピーは貼り付けと同じく履歴に入れない（`copy-snippet`）。同じ秒に入った項目の順を保つため、時刻は既存の最新より 1 ms 後にする。
- **M17**: 日付の見出しを暦日で決める（今日・昨日・今週・今月・それ以前）。週の始まりは地域の設定（`LOCALE_IFIRSTDAYOFWEEK`）。見出し「以前」は C# と同じ「それ以前」に。
- **M19**: 続けての質問は、終わったやり取り（完了・停止で答えのあるもの）を前に付けて送る（C# `PromptFor` と同じ文面）。32,000 単位を超えたら古いものから外す。
- **M21**: ブラウザに回す AI（Gemini、ChatGPT、Microsoft 365 Copilot）への質問は、AI 画面・ランチャー・検索アクションのどこからでも確認ダイアログ →「コピーして開く」を通す。URL に質問を入れない（バックエンドの直接経路も公式の入口だけを開く）。ChatGPT と Copilot のアプリ内回答（H11）は保留のまま、ブラウザへの引き渡しとして扱う。

## DEC-0025: 監査 M20（AI の設定）

- **日付**: 2026-12-03
- **既定のモデル**: C# `AiModelChoices` と同じ並び（自動、有効な AI ごとに「既定」、一覧のモデル、一覧に無い選択中のモデル）。選ぶと `defaultProvider` とその AI の `model` を書く。対象は Claude・Codex・Ollama（ChatGPT と Copilot はブラウザへの引き渡しのため、H11 と合わせて保留）。
- **モデルの一覧**: Ollama の `/api/tags` を、Settings › AI を開いたときと接続先を変えたときだけ別スレッドで読む（3 秒で接続を諦め、1 MiB まで）。リモート・クラウドのモデルは出さない、重複は 1 つに。読めなければ前の一覧を残す。常駐の取得や定期取得はしない（性能を落とさないため）。Claude と Codex の CLI はモデル一覧を返さないので「既定」と選択中のモデルだけ。
- **隠すモデル**: モデルごとのスイッチで `hiddenModels` に出し入れする。選択中のモデルは隠さない（C# と同じ）。
- **実行ファイル・接続先**: Claude・Codex・Gemini の実行ファイルと Ollama の接続先を編集できる。接続先はこの PC の HTTP（localhost、127.0.0.1、[::1]）だけ。空にすると既定の接続先へ戻す。
- **書き込み**: C# `AiSettingsConverter.Write` と同じく `model`・`hiddenModels`・`endpoint`/`executable` を書く。`keepWarmMinutes` など知らないキーは残す（Rust 版は都度起動の CLI のため保温は使わない）。
- **保留**: Copilot のテナント・クライアント ID（H11 と一緒に）。

## DEC-0026: 監査 M22（セットアップ・アンインストール・ショートカット）

- **日付**: 2026-12-03
- **セットアップ**: `friday.exe` の隣に `release.json` があり、導入先の版でないとき（C# `NeedsSetup`）だけ、常駐の前に尋ねる。判定はファイル 2 つを見るだけで、フォルダは走査しない（起動を遅くしないため）。開発ビルドは `release.json` が無く、debug ビルドは判定しないので `cargo run` では出ない。C# のセットアップの窓の代わりに Windows の確認（MessageBox）を 2 回出す（入れるか、デスクトップに置くか）。ComCtl32 v6 のマニフェストが保証されず TaskDialog は使えないため。`release.json` と照らした `friday.exe` を導入先へ写し（更新と同じ `stage` を使う）、スタートメニュー（と選べばデスクトップ）に `Friday.lnk` を置き、入れた版を起動して終わる。サインイン時の起動の選択は出さない（設定の既定に従う）。
- **ショートカット**: `IShellLinkW` + `IPersistFile` で書く（C# `ShellLink`）。名前は C# と同じ `Friday.lnk`（Run キーの値「Friday」と同じく C# 版と共有）。更新やセットアップで起動した版は、スタートメニューと（あれば）デスクトップのショートカットを自分へ向け直す（C# `AfterLaunch`。後片付けのスレッドで行う）。
- **アンインストール**: 設定の「情報」から。導入先の版で動いているときだけ使える（開発版では理由を表示）。行の中で確認し、「設定とデータも削除する」を選べる。始めると、終了を待って版のフォルダと空の導入先を消す cmd を起動し（C# `CleanupArguments` と同じ文面）、サインイン時の起動とショートカットを外して終了する。データの削除はアプリのループが終わった後に行い、画像・文書の形式は消さずにそのフォルダを開く（C# `Finish`、ADR-0028）。
- **ログ**: 「情報」に「ログ」の行を足した。`friday.log` を書くのは M23。
- **保留**: はじめての案内（5 段の窓）。`FEATURE_MATRIX.md` で「オンボーディング仕様未確定」とされており、通知の窓（M24）と同じ遅延生成の別窓の仕組みが要るため。

## DEC-0027: 監査 M23（friday.log と異常終了の記録）

- **日付**: 2026-12-03
- `%LOCALAPPDATA%\Fridayriday.log` に C# `AppLog` と同じ形（`yyyy-MM-dd HH:mm:ss.fff [LEVEL] 本文`、1 MB を超えたら `friday.log.1` へ回す）で書く。書けなくても本体は止めない。
- これまで `eprintln!`（`windows_subsystem = "windows"` で捨てられていた）だった警告は、`log_warn!` でログへ書く（debug ビルドは標準エラーにも出す）。
- panic はどのスレッドでも、本文と場所をログに書いてから既定の処理に渡す（C# の未処理例外の記録）。起動時に版を 1 行書く。
- 書くのは本物のアプリだけ（`app_log::enable()`）。テストやヘッドレス実行は利用者のログに触れない。アンインストールでデータを消す前に止め、フォルダを作り直さない（C# `AppLog.Stop`）。
- 秘密情報（API キー・トークン）は書かない。

## DEC-0028: 監査 M31（OS の「アニメーション効果」）

- **日付**: 2026-12-03
- 動きを減らすかは「OS のアニメーション効果がオフ」または「アプリの『動きを減らす』がオン」で決める。アプリの設定は減らす方向にだけ効き、OS がオフにした動きを戻さない（C# は `UISettings.AnimationsEnabled` だけを見る。Rust の設定行は残す）。OS の値は Rune が保持するもの（`Cx::system_reduced_motion`）を読み、余分なシステムコールはしない。

## DEC-0029: 監査 M24（通知の窓）

- **日付**: 2026-12-03
- C# `NoticeWindow` を Rune の overlay で作る（右下、幅 364、地 #202124、左に顔 `:( :D :o :! :x`、題名・文言・括弧のボタン 1 つ）。前面を奪わない。押すと閉じる。6 秒（警告・失敗・ボタン付きは 10 秒）で消え、ポインターが乗っている間は残す。新しい通知は前の通知を置き換える。
- `release_gpu_when_hidden` で、出すまで窓も GPU のサーフェスも作らない（常駐のメモリを増やさない。C# の「使うまで作らない」と同じ）。
- 出すもの: ショートカットを登録できない（失敗の組が変わったときだけ）、新しい版を用意した（「再起動して更新」）、更新して起動した（「更新しました」）、セットアップで入れた版の初回（「インストールしました」。C# はここで案内を開くが、案内は保留のため通知にする）。通知の内容は `friday.log` にも書く。
- 起動時の通知は C# と同じ順に 1 つだけ: 設定ファイルの警告 → インストール・更新 → 設定ファイルを作った。

## DEC-0030: 監査 M25・M29（設定ファイルの初回作成と読み込みの失敗）

- **日付**: 2026-12-03
- 初回起動で `settings.json` を作る（ホームフォルダを深さ 6 で、クイックリンク「Friday 設定ファイル」1 件）。C# の 2 件目のクイックリンクは開発者向けの URL なので入れない。書き込みは一時ファイルからハードリンクで公開し、途中で落ちても壊れた設定を残さない。
- 型の合わない値（`settings_type_error`）や読めない設定は既定値で起動し、保存を拒む（ユーザーのファイルを上書きしない）。理由は起動時の通知と `friday.log` に出す。
- M29: `taskInbox` が空なら「タスク」、同じ名前の個人コマンドは 2 件目以降を読み飛ばす（C# と同じ）。

## DEC-0031: 監査 M26・M27・M28（C# と行き来できる設定の値、初回の既定値）

- **日付**: 2026-12-03
- **M26**: 検索エンジンは C# `SearchEngine` の名前（`Google` / `Bing` / `DuckDuckGo` / `YahooJapan` / `Custom`）だけを書く。C# は知らない名前があると設定ファイル全体を捨てるため、読み込みで旧値 `Yahoo` は `YahooJapan`、知らない名前は `Google` に直す。画面の選択肢は 4 つを巡回し、`Custom` は「カスタム」と表示する（URL は settings.json で編集。押すと Google へ移る）。
- **M26 保存期間**: 30 / 90 日・無期限（Rust だけの選択肢）は残す。C# はこれらを 7 日として読み、ファイルは捨てない。C# へ戻して保存すると 7 になる。
- **M27**: 初回に作る settings.json に C# `CreateDefault` の値を書く（テーマ System、濃さ 50、スニペット・AI・計算の桁区切りは切）。キーの無い既存ファイルの扱いと `FridaySettings::default()` は変えない（C# は全キーを書くので、C# から移った人には影響しない）。M25 より前に Rust で使い始め、settings.json を持っていない人も、次の起動でこの値になる。
  - 背景の材質（Rust は LiquidGlass）が既定でオンなのは DEC-0005 と利用者の指示のまま。
  - `startWithWindows` は true のまま。C# のセットアップの窓は「サインイン時に起動する」が既定でオン。Rust のセットアップ（M22）はこれを尋ねない。
- **M28**: 7e78925 で対応済み（`backup.rs` の `COVERAGE` で、PC 固有の値は運ばない）。

## DEC-0032: 監査の低優先度（ランチャー・ノート題名・スニペット）

- D1・D5 は、引用符の内側の前後空白を除き、Windows の無効パス文字を拒否する。ワイルドカードの * と ? は通し、拡張長パスも扱う。
- W1 は、実行ファイルのパスの大文字小文字を文字単位で比較し、ß を SS と同一視しない。M3 は、入れ子の括弧を含む Markdown リンクから表示文字だけを取り出す既存の動作をテストで固定した。
- B2-06 は、スニペットを行単位で読み込む。欠けた名前・本文・ID を補い、重複 ID に連番を付ける。型が不正な行は読み込み時に飛ばし、手で修復できるよう保存時にも保持する。
- L22 は、カスタム検索 URL の設定に問題があっても、有効な Web 検索のフォールバック行を表示する。選択して実行したときにエラーを出す。
- L21・L24・L25・L30 は、スニペット検索のコマンド名、ゴミ箱に移動できない場合、タスクの切り替え、クリップボードへのコピー失敗の文言を揃えた。プレビュー本文にコピー操作がないため、文字数付きの成功メッセージは対象外とした。

## DEC-0033: 監査の低優先度（トレイ・スタートアップ・AI）と保留

- **日付**: 2026-12-03
- **L-03**: トレイのメニューを C# に合わせた。用意できた更新があれば先頭に「再起動して x.y.z に更新」、「設定ファイルを開く」、更新が使えて未用意なら「更新を確認」（終わったら結果を通知）。無効な機能（クリップボード・タイル・Notes・ウィンドウ切り替え）は出さない。Rust だけの「ファイル検索」「ホットキーを再登録」は残す。
- **L-05**: 「サインイン時に起動」が切なら、起動のたびに残った登録を消す（レジストリ 1 回）。入の再登録は導入した版だけ（開発版や持ち運び版が自分を登録しないように）。
- **A-06**: AI の自動選択を C# の順（claude → codex → ollama → chatgpt → copilot）に、CLI は見つかるものを優先。Gemini は自動では選ばない（@gemini で指定）。Ollama は質問のたびに接続を調べない。
- **B2-13 / A-07**: Ollama は `/api/chat` に `messages`（system と user）を送る。CLI の `keepWarmMinutes`（プロセスを残す）は保留（常駐のプロセスとメモリが増える）。
- **保留**:
  - WU-02（タイルを最前面にしない）: 前面化の不具合を直した経路で、留めた窓が隠れない保証を外すため。差は留めたときだけ。
  - WU-09（タスクの前に Notes を保存）: Notes は別の窓の状態で、同期で保存させる経路が要る。差は書いてから 300 ms 以内の操作だけ。
  - L-04（終了を止める）: Rune の `on_quit` に中止が無い（vendor の変更が要る）。
  - L-06（ADR-0167 の一度だけの移行）: Rust の既定は既に切。C# から来た人は印のファイルを持つ。Rust で入にした人を切に戻さない。
  - L20（ドラッグアウト）、WU-03・WU-04（Notes の地色・フェード）は別作業。L23・L26・L27・L28 は DEC-0034 で対応。
- **A-06 の性能**: CLI の検出（PATH の走査）は設定の AI 画面の描画ごとに呼ばれるため、結果を 3 秒使い回す（以前からの走査も減る）。

## DEC-0034: 監査の低優先度（プレビュー・Ctrl+E・インライン引数・クリップ）

- **日付**: 2026-12-03
- L23: ファイルの情報欄を名前、場所、種類、サイズ、作成日時、更新日時の順にした。フォルダーでは項目数も表示する。種類名の取得はプレビュー時に行い、拡張子とフォルダー種別で結果をキャッシュする。
- L26: Ctrl+E は選択した個人の Quicklink、Command、スニペットを設定の編集フォームで開く。Quicklink と Command は元の ID で保存する。アプリは設定の「アプリ」を名前で絞り込む。共有定義は編集対象外。
- L27: 選択式はテンプレートの初期値から始まり、必須欄が空ならそこへフォーカスを移す。選択範囲がなくカーソルが欄の端にあるとき、左右キーで隣の欄か検索欄へ移る。行を切り替えると入力欄を初期化する。各行の入力値の保持と Ctrl+Enter の変更は今回の対象外。
- L28: 空の履歴と検索の一致なしで文言を分けた。コピー元とコピー日時は保存済みの情報を表示し、単語数はテキストのプレビュー時に数える。コピー操作名を「クリップボードにコピー」にした。「AI で…」は既存の処理を使う。


## DEC-0035: C# UI 同一性ルールの撤回と Apple Liquid Glass HIG 準拠の質感調整・Notes 透過復旧・浮遊 UI の Glass 化

- **日付**: 2026-12-03
- **背景**: ユーザー指示により、①「UI は C# と同じにする」というルールが存在する場合は撤回すること、②不透明化していた Notes を透過・Glass 化すること、③マット過ぎず光沢があり過ぎない、本家 Apple Liquid Glass（`$apple-design` / `liquid-glass.md` / `materials.md` / `color.md` / `dark-mode.md`）を参考にした質感へ調整し、アプリ内の浮遊 UI へ Glass 化を広げることを決定。
- **決定**:
  1. **C# UI 同一性ルールの撤回**: 機能・データ互換性（設定・索引・バックアップ・ショートカット等）は維持しつつ、**UI・質感・コンポーネント選定については C# WinUI に合わせる制約を撤回**し、Apple Human Interface Guidelines（Liquid Glass 2 層モデル：浮遊機能レイヤーのみ Glass、コンテンツレイヤーは標準マテリアル）を基準とする。
  2. **光学シェーダー・プリセットの本家 Liquid Glass 調整（`friday-ui-glass` / `friday-ui/src/glass.rs`）**:
     - Dark・Light 双方の縁から泥臭い内側暗帯（旧 `dark_edge` / `inner_shadow`）を撤去し、滑らかな曲面屈折（`REGULAR`/`THICK`/`CLEAR` `dispersion: 0.035–0.055`, `rim: 0.56–0.60`, `blur: 6.5 / 11.5 / 1.2`, 縁ブラー比 `0.14`, 上面ドームリフト `dome_top`）と 1px のシャープなスペキュラヘアラインへ再調整。`Glass::Menu` のティントは可読性と屈折のバランスから `0.38 / 0.34`（Dark / Light）に設定（`Thick: 0.08/0.05`, `Regular: 0.02`, `Clear: 0.0`）。
     - Settings ウィンドウも同様に `transparent: true`・`UiGlassCompositor::new()`・4 MB `GpuMemoryPolicy`（`.release_gpu_when_closed()` 維持で閉鎖時 VRAM 0 B）を有効化し、サイドバーを `4 px` インセット・同心円 `6 px`（`RADIUS_WINDOW(10) - 4`）の浮遊 `Glass::Regular` へ移行。タイトルバーの「パレットへ戻る」・HUD も `Glass::Regular` 化。
  3. **Notes ウィンドウの透過復旧＆全浮遊部品の Liquid Glass 化（`friday-app/src/notes_window.rs` / `friday-ui/src/windows_view/notes.rs`）**:
     - DEC-0010 / DEC-0019 の CPU 固定・不透明化を改め、`transparent: true`・`UiGlassCompositor::new()`・4 MB `GpuMemoryPolicy` を有効化（`.release_gpu_when_closed()` は維持するため、閉鎖時の VRAM は引き続き 0 B）。
     - Notes の浮遊ツールバー・書式バー・空状態作成ピル・検索バー・HUD を `Glass::Regular`、ノート一覧スイッチャー・見出しメニュー・ごみ箱確認ダイアログを `Glass::Menu` へ移行し、本文スクロール端に `ScrollFade(14.0)`、ごみ箱確認の破壊的ボタンに単色プライマリ背景（`fixed::DESTRUCTIVE`＋白文字）を適用。
  4. **新規 Glass 適用（浮遊機能レイヤーのみ）**:
     - **Palette**: ファイル検索／クリップボードのヘッダー右フィルタボタン（`filter-button`）を `Glass::Regular` 化し、ランチャーの `AI に聞く` ピルと統一。
     - **Tile Launcher**: 浮遊検索オーバーレイ（`tile-search-bar`）を `Glass::Menu`、エラー通知バー（`tiles-status`）を `Glass::Regular` へ移行。
     - **Window Switcher**: 絞り込み検索バー（`switcher-query-field`）・フィルタチップ（`このモニターだけ` / `このアプリだけ`）・下部ヒントピル（`switcher-footer-pill`）を `Glass::Regular` 化（ウィンドウサムネイルカードはコンテンツレイヤーのため Glass 非適用）。


## DEC-0036: Apple HIG による UI/UX 仕上げ（Light ガラス・薄いウィンドウ面・同心円半径・コンパクトなショートカット記録）

- **日付**: 2026-12-03
- **背景**: DEC-0035 の方針（C# UI 同一性の撤回）に沿い、`$apple-design`（`liquid-glass.md` / `materials.md` / `layout.md` / `motion.md`）を基準にした仕上げ。
- **決定**:
  1. **Window Switcher / Tile Launcher の面を薄くする**: `widgets::window_surface_with(.., SurfaceDensity::Airy)` を追加。Acrylic の scrim を標準の 55 %（既定 0.62/0.74 → 約 0.34/0.41）、輝度ブレンドを 60 % にする。Palette・Notes・Settings は標準のまま。ライブブラーが無い環境のマット代替（0.94）と Opaque は変えない。
  2. **Light モード専用の光学補強**: DEC-0035 で整えた共通光学をベースに、Light のみ `light_range` の下限を 0.60/0.66/0.14 へ下げ（背景が透けて白いマットにならない）、色収差を ×1.7、`body_opacity` を ×0.82、影を 0.85 → 1.0 とした。シェーダーに Light 専用（`lt = 1.0 - dark` で Dark 時は無効）で (a) 曲面の肩の青灰色の薄い陰（`bevel_shade`）、(b) 1px の寒色アウトライン（`edge_def`）を追加し、鏡面ハイライトを約 1px 内側へ寄せて「明るい内縁＋細い外縁」にした。
  3. **同心円の半径**（外側 − 余白 = 内側）: Notes の pill（外径 18、余白 4）内のボタンは全て 14（`note_button` は `size/2` の円形）。検索バーは 17 のカプセル（24px ボタン＝12）、ノート一覧は余白 6 で行 6、空状態ボタンは 14、Switcher の選択リングはカード 8 ＋ 余白 9 ＝ 17、Settings のサイドバーは窓 10 − 余白 4 ＝ 6。
  4. **Notes のモーション**: 書式バーは `animated_changes()` ＋ `Spring(0.42, 0.12)` でガラス・クリップ・幅を同じバネで開閉（wrapper を fade しないので `effect_backdrop` は壊れない）。ボタンは 0.82 倍から 18ms ずつずらして出入り。ホバー／選択の塗りは `Spring(0.18, 0)`、押下は 0.92 倍。トグル時は `tx.animated()` でフォーカス移動による即時化を避ける。
  5. **設定のパレット**: テーマが ダーク → ダークのみ、ライト → ライトのみ、システム → 両方を表示。
  6. **ショートカット記録**: 下に開く複数行の callout とプリセットを廃止。28px のカプセル 1 つに、キーキャップ／「クリックして記録」、右に ↺（既定と違うとき）と ✕（設定済み）を内包し、休止時 78 %（コントラスト 3:1+）・ホバー／フォーカスで 100 %。記録中はアクセントの輪郭・赤いドット（1 回のポップと 2 回の呼吸の有限シーケンスで `idle_tests` 準拠）・押している修飾キー・インラインのキャンセル。✕・↺・キャンセル押下後はレコーダー欄へフォーカスを戻す。Window Management 無効時は `hotkey_recorder(..., enabled=false)` で子ボタン含め `disabled(true)`・`on_press` 非付与とし、`toggle_hotkey_recording` 側でも拒否する。
- **今回触れていないこと**: `state::HotkeyTarget::presets()` / `apply_hotkey_preset`（UI からは使わなくなった。衝突検査のテストで使用）、Tile Launcher の個別部品の半径。

## Raw Input の再登録とガラス描画のメモリ削減（2026-12-03）

- winit の初期化とネイティブウィンドウ作成後に Raw Input の登録先を確認し、上書きされた Friday の登録を復元する。デスクトップの2クリックは DPI 別の OS 設定と軸別の許容幅を使い、UI Automation の確認結果には少なくとも1.5秒の猶予を設ける。Ctrl の2タップは最初に離してから次に押すまでを計測する。
- ガラスは半解像度4段のぼかしとハードウェアのトリリニア補間を使う。鮮明な背景と低ブラーの屈折はフル解像度の背景から読み、RGB の屈折は最大3サンプルで計算する。Rune が描画順に上書きする背景の内容は各スロットで取り直し、同じビューのバインドは再利用する。
- Palette と Switcher は非表示時にガラス用のぼかしテクスチャを解放する。GPU サブアロケータのブロック設定を 2〜4 MiB にし、バックエンドのアイコンは休止時に最近の32件まで残す。
- ダークモードのガラスは `thickness = 1.12`（depth・refraction・outer lens・`body_opacity`）と `rim * 0.76` に加え、`Glass::tint` をダークのみ微増（`Regular: 0.04` / `Thick: 0.11` / `Menu: 0.42`、`Clear` とライトは据え置き）して質感を少しだけ厚くする。
- Notes の書式バーは右下を起点（`.self_end()`）に左上へ開閉し、`note-format` トグルボタンに `.ride_trailing().self_end().frame_motion(BAR_SPRING)`、`tools_inner` に `.ride_trailing()` を与えて開閉中も軸が動かないようにする。footer 高さは 52px 固定とし、狭い幅で 2 段になる間はエディタ下端に `pb(24)` と `scroll_margin(30)` を足してガラスバーと重ならないようにする（`liquid-glass.md › The two layers` / `motion.md › Providing feedback`）。

## DEC-0037: 非表示時のコミットサイズ調査と通知・トーストの CPU 描画

- **日付**: 2026-12-04
- **背景**: 非表示時のコミットサイズが C# 版 230,260 K に対し Rune 版 361,008 K と報告された。隔離データ（実プロファイルの写し、278,201 件の索引）で bench ビルドを起動し、`PrivateMemorySize64`・`VirtualQueryEx`・GPU Process Memory カウンタで内訳を測った（GTX 1660 / DX12）。
- **内訳（非表示時）**:
  - トレイのみ（窓なし）: 約 41〜44 MB。
  - 最初に GPU で描いた時点で約 +125 MB。D3D12 デバイスと NVIDIA ドライバの固定分（1 GB 予約内 約 30 MB、32 MB 予約の書き込み結合領域、共有セクション約 36 MB など）。wgpu のサブアロケータが持つのは 12〜16 MB だけ。
  - パレット・設定・Notes・Tiles・Switcher の開閉、ファイル検索、索引の再走査を繰り返しても 165〜230 MB で頭打ちになり、リークは見つからなかった。増える分はドライバ内部プールの最大使用量（wgpu-core のコマンドエンコーダのプールは縮まない）で、繰り返しても増え続けない。
  - 閉じた二次窓の GPU は Rune が 5 分保持する（`render/warm.rs` の `PARKED`）。閉じた直後に戻らないのは仕様。
- **決定**:
  1. 通知（`notice.rs`）とスニペットのトースト（`snippet_toast.rs`）を `RendererKind::Cpu`（レイヤードウィンドウ）で描く。塗り・枠・文字・グリフだけなので見た目は同じ（スクリーンショットで確認）。起動時のホットキー衝突の通知だけで D3D12 デバイスができていた。通知を出した常駐は 166 MB → 46 MB、トーストは 約 42.8 MB のまま。
  2. 非表示時にパレットの GPU を捨てない。捨てると次の表示が 5 ms → 約 480 ms（デバイス作成 約 280 ms ＋ガラス初期化 187 ms）になり、性能を落とすため。
  3. `HeapSetInformation(HeapOptimizeResources)` は A/B で差がなかったため入れない。
- **保留**: ドライバ内部プールの縮小は wgpu-core（コマンドエンコーダのプール）の変更が要るため保留。

## 非表示ウィンドウと検索スナップショットのメモリ保持（2026-12-04）

- 非表示中はバックエンドの通知を取り込み、検索結果とプレビューの再生成は表示まで延期する。全ウィンドウが非表示になった後に共有の SQLite ページキャッシュと検索索引の余剰容量を解放する。設定画面が閉じた際は開いているバックアップを破棄する。
- FSN2 の postcard 形式を維持し、メモリ内ではディレクトリごとにファイル名を連続領域に格納する。復元時はソースごとに索引へ取り込み、ソース内の並列処理を維持する。
- Windows の保持ウィンドウは非表示時にスワップチェーンを 1×1 に縮め、描画前に実寸へ戻す。D3D12 デバイス、パイプライン、HWND は保持する。範囲再走査で残るディレクトリ行は次の差分・完全走査が表を置き換える際に回収する。

## 二次ウィンドウの寿命・ショートカット・通知タイマー（2026-12-11）

- **M3**: 二次ウィンドウ（設定・Notes・Tiles・Switcher）は開くたびに単調増加の番号を持つ。Rune の `on_close` などのフックは `fn` ポインタで番号を捕捉できないため、各ウィンドウのバックエンドプロキシ（`Box` の番地は状態が生きている間は一意で不変）から番号を引く表を `friday-app` に置いた。`friday-ui` の `FridayUiState` には手を入れていない。閉じかけの古いウィンドウは、登録中の番号と一致するときだけ登録・waker・開いている数を消す。
- **M2**: Settings / Notes / Tiles で `Ctrl+,` と `Alt+1..5` を押したら、閉じるだけでなく指定先を開く。判定はキー自体で行い、Esc や「パレットへ戻る」は従来どおり閉じるだけにする（`active_window` の変化だけで判定すると閉じるたびにパレットが開くため）。Notes は保存して隠したあとに開く。保存できなければ切り替えない。
- **M4**: 設定がショートカットを記録している間はグローバルショートカットを全部解除する。記録の終了・取り消し、設定のフォーカス喪失、設定を閉じたときに登録し直す。解除中は `register_shortcuts` の全経路（設定変更、Switcher、衝突の再試行）が何もしない。
- **M6**: Switcher の非表示処理を1つの関数にまとめ、外から隠された場合（`on_visibility(false)`）も同じ処理をする。`switcher_shown_at` を先に消してから登録し直す（残っていると Switcher 用だけが登録され、ほかのホットキーが効かなくなる）。2回目の呼び出しでは登録し直さない。再表示のあとに届いた古い非表示イベントは無視する。
- **B08 / H2 / M02**: 設定は保存に成功したときだけ共有設定・他ウィンドウに反映し、起こす。保存に失敗したウィンドウは編集内容を残す（エラー HUD のまま）。AI の会話キャッシュは会話の指紋（件数・各回答の長さ・状態）が変わったときだけ捨てる。外部編集による設定の再読込で Notes のキャッシュを捨てるのは、保存先か Notes の有効・無効が変わったときだけ。Notes の保存・タスク操作では、隠れているパレットを起こさない。
- **M03**: 通知とスニペットのトーストは、表示ごとにスレッドを作らず、オーバーレイごとに1本のタイマースレッド（`Mutex` + `Condvar`、期限の差し替え可）を使う（`deadline_timer.rs`）。
- **L4**: ドラッグされた URL 形式（`CF_UNICODETEXT` を含む）は先頭 8 KiB だけを読む。その範囲に終端 NUL がなければ URL ではないとみなし、切り詰めた URL は使わない。
- **項目8**: 作業セットの縮小が 15 秒のクールダウンで飛ばされた場合は、クールダウンが終わってからパレットを起こして縮小する（これまでは縮小しないままだった）。

## 外部アプリへの貼り付け（クリップボード・スニペット・AI、2026-12-11）

C# `Shell/Paster.cs` と `MainWindow.Clipboard.cs`（`PerformClipAsync` / `PasteInPlaceAsync`）に合わせた。

- **シーケンス番号**: 4 つのクリップボード書き込み関数は `GetClipboardSequenceNumber` を `CloseClipboard` の前に読んでいた。閉じるときに CF_TEXT などの合成形式が作られて番号が進む（テキストで +3、実機で確認）ため、貼り付け前の照合が必ず失敗し「クリップボードが変更された」として中止されていた。番号は `CloseClipboard` と所有ウィンドウの破棄の後に読む。自分の書き込みを履歴の監視が外部の変更と誤認する問題も同時に直る。
- **非同期の貼り付け**: 前面の移動だけを UI スレッドで行い（Friday が前面のうちでないと Windows が許さない）、80 ms の待機・修飾キー待ち・`SendInput` は `friday-paste` スレッドで行う（`paste.rs`）。UI スレッドはすぐ戻ってパレットを隠す。送る前に毎回、貼り付け先が生きていて前面にあり、クリップボードが変わっていないことを確かめる。ワーカーの失敗は `friday.log` に書く（HUD には出さない。C# も同じ）。
- **修飾キー**: Alt・Shift・Win だけを最大 600 ms（15 ms 間隔）待ち、離されなければそのキーを離す入力を先に送る（中止しない）。Ctrl は待たない（Ctrl+1..0、Ctrl+Shift+Enter で押されたまま）。削除がある場合は Ctrl を離す入力も先に送る。Backspace は 16 回ずつ 10 ms 間隔で送り、最後の 16 回と Ctrl+V を 1 回の `SendInput` にまとめる。Raw Input の `modifiers_pressed`（Ctrl を含む）はキーワード展開用にそのまま残す。
- **前面の移動**: 貼り付け用の `activate_for_paste` は `SetForegroundWindow` が成功すれば、その場で `GetForegroundWindow` が一致しなくても成功とする（C# `Paster.Activate`）。`set_foreground` 自体は変えない。
- **開いたまま貼り付け（Alt+Enter）**: パレットを前面に戻すのは、貼り付けワーカーが終わってから 150 ms 後（固定の 150 ms ではない）。それまでフォーカス喪失を無視する期限も延ばす。
- 合成キーに目印（`dwExtraInfo`）は付けない。Raw Input は `hDevice == 0`（`SendInput` の入力）を読まないため、キーワード展開や Ctrl 2 回押しには届かない。

## 二次ウィンドウを閉じた後の Private Commit 調査（2026-12-11）

- **背景**: Settings / Notes / Tiles / Switcher を開閉したあとに Private Commit が下がらない、という報告の調査。計測は `--features bench`、隔離した `FRIDAY_DATA_DIR`、Win32 の `PROCESS_MEMORY_COUNTERS_EX`、`VirtualQueryEx` の領域差分、`HeapSummary`、PDH GPU カウンターで行った。同一バイナリでも 1 回ごとに ±40 MiB 振れるため、3 回の中央値で比べた。
- **根本原因（確定）**:
  1. NT ヒープは原因ではない。`HeapSummary` のコミットは 71.7 MiB で横ばい、確保済みは 37.6 → 49.4 MiB（パレットだけの状態から +4 MiB 程度）。`RealBackend.notes`（H3）も含めて Rust 側の保持は小さく、本文を手放す変更は入れていない。
  2. 増分の大半は `VirtualAlloc` された GPU / ドライバー側のメモリ。PAGE_WRITECOMBINE の 32 / 32 / 19〜31 MiB ブロックはパレットのデバイス、Settings を開くと 21〜28 MiB の WC ブロックが増える。ウィンドウを閉じると GpuDed（VRAM）は戻るが、GpuShr（約 65 MiB）と WC ブロックは残る。サイズはウィンドウ面積に比例し、2 回目以降の開閉では増えない（リークではなく上限）。DEC-0037 の「ドライバー内部プールの最大値」と同じ結論。
  3. デバイスを 1 つも持たない下限は約 163 MiB（トレイ 48 MiB に対し）。Settings だけ開いて閉じ、縮小しても 5.5 分後まで GpuDed 9.1 / GpuShr 40 MiB が残る。一度でもデバイスが作られると、アプリ側では戻せない固定コスト。
  4. 二次ウィンドウは `gpu_pool` でパレットのデバイスを共有する。パレットだけで 195〜230 MiB、全部開いて閉じて hide したあとは 237〜271 MiB（約 +40 MiB）。
- **ウィンドウごとの寿命（コード確認）**: Settings / Tiles は `app.close()` → `Life::Finished` → `cleanup_hosts` で Host・HWND が破棄される。Notes は Esc で `app.hide()` となり、Rune の `release()` で HWND と GPU は解放され、Host と状態だけ残る（`esc notes` の差は約 −2 MiB で、閉じ直す価値なし）。Switcher は HWND とレンダラーを意図して保持する（Alt+Tab の応答性）。コンポジターの `transient_release` はピラミッドのみ破棄し、残りは小さなパイプライン。
- **採用した変更**:
  - **Switcher のアイドルクローズ**（`idle_close.rs`）: 非表示から 60 秒たったら、UI スレッドで Switcher を閉じて Host・HWND・（Switcher だけがデバイスを持つ場合は）デバイスを破棄する。再び開けば作り直す。タイマーは `DeadlineTimer`（遅延生成の 1 スレッド）。世代カウンターで、再表示や再 hide と競合した発火を捨てる。`on_close` は `is_registered_instance` のときだけ hide を呼ぶ（閉じた古いインスタンスが新しいものを隠さない）。
  - **hide 後の縮小の遅延**: `trim_after_secondary_hide` は 1.5 秒待ってから `maybe_trim_working_set` を走らせる（Rune がウィンドウを解放する前に縮小していたため）。コミットへの効果は測定できなかったが、順序の誤りは直した。
  - bench 用に `heap <label>`（全 NT ヒープの `HeapSummary` をファイルに追記）と `esc notes` を追加（`FRIDAY_BENCH_HEAP_LOG`）。
- **計測（中央値 3 回、基準は同一コードに bench コマンドだけ足したビルド）**: 単位は Private Commit MiB / Private WS MiB / ハンドル / スレッド。
  - Alt+Tab のみ（トレイ → Switcher 開閉 → 放置）: 基準 +100 秒 185.3 / 15.8 / 791 / 43 → 変更後 157.1 / 13.2 / 762 / 43（**約 −28 MiB**。3 回中 2 回は 150〜157、1 回は 185 で基準と同じ）。
  - フル（open-files → `query pdf` → 4 ウィンドウ開く → 全部閉じる → hide）: トレイ 47.7 / 6.7 / 236 / 27 → 変更後 48.9 / 6.6 / 236 / 27。4 つ開いた状態は 305.6 → 311.3（誤差）。hide +5 秒は 265.5 / 10.0 / 762 / 48 → 269.3 / 9.9 / 764 / 49（変化なし）。hide +100 秒は 265.9 / 23.9 / 843 / 43 → **253.7 / 13.3 / 840 / 44（約 −12 MiB、Private WS −10 MiB）**。
  - 可視 HWND は hide 後に 0（`Winit Thread Event Target` の大きさ 0 のヘルパーを除く）。ハンドルは hide の 15〜30 秒後に約 +120 まで増えて約 2 分で戻る。Tiles を開くと約 +100（シェルのアイコン処理）。
  - Switcher を閉じて 100 秒後の再オープンで HWND が可視になるまで約 22 ms（初回描画までは未計測）。
- **試して戻したもの（再試行しない）**:
  - Rune の wgpu Instance キャッシュを解放する（`live_strong=0` を確認）: 効果なし。Settings だけの実測で約 193 MiB と、基準（163〜166）より悪化。
  - ウィンドウを閉じる経路で Rune が GPU 解放の完了を待つ（`wait_indefinitely` のポーリング）: 同様に悪化（開いた状態 272 対 237、閉じた後 193 対 163〜166）。
  - Notes のアイドルクローズ: 保持している CPU 側の状態が小さく（約 2 MiB）、効果なし。
- **ユーザーの判断が要る選択肢（実装していない）**: パレット自身のデバイスを長時間アイドルのあとで破棄する。デバイスなしの下限は約 163 MiB で、パレットだけの 195〜230 MiB から約 30〜75 MiB 下がる見込み。代償は次の表示で約 480 ms（DEC-0037 と同じ）。DEC-0037 で見送った判断のままにしてある。
- **注意**: アイドルクローズは常駐スレッドを 1 本増やす（最初の `arm` で遅延生成）。Switcher の最初の Alt+Tab 後に生成され、トレイだけの状態のスレッド数は変わらない（27）。

## 設定画面・クリップボード・Quick AI の 4 修正（2026-12-16）

- **Notes「タスクの追加先」の文字ズレ**: 高さを直接指定した単一行 `text_input` は、Rune の既定（`align_y = Start`）で文字が上に寄る。他の設定入力欄と同じく、`row().h(28).px(8).center_y()` の箱に入れて箱が高さ・枠・フォーカス色を持ち、入力欄は `grow(1)` にした（キー `notes-inbox-input` は据え置き、箱は `notes-inbox-box`）。他の設定入力欄（フォルダ追加・ウィンドウの間隔・設定検索）は元から同じ形で、ズレはない。
- **クリップボード履歴の画像サムネイル**: 左リストの画像クリップは、試作のグラフ風アイコンの代わりに実際の画像を 24 pt の角丸枠に正方形で中央を切り出して表示する（`FridayBackend::resolve_clipboard_thumbnail`、既定は `None`）。
  - バックエンド（`clipboard_thumbs.rs`）は、アイコンサービスと同じく非ブロッキング。上限 64 件の LRU と、遅延起動して待機中は Condvar で眠る 1 本のワーカー。読めない画像は「失敗」としてキャッシュし、毎フレーム再デコードしない。同じ `IconBitmap::id` を返し続けるので、UI のテクスチャは 1 回だけ作る。
  - 完成は `poll_icons_ready` に合流し、再検索なしで再描画する。ビューを隠すと `release_view_caches` が全て破棄する。
  - 読み込み中・画像なし（`file_missing`）・サムネイルを持たない backend（モック）では、グラフ風の試作アイコンをやめて、画像グリフの中立タイルを出す。
  - 右ペインの `clipboard_preview`（単一リクエスト）は共有しない。行が右ペインの取得を奪い合うため。
- **Ctrl+C で選択中の項目をコピー**: 検索欄・引数欄・Ctrl+K の絞り込み欄に選択テキスト（または IME 変換中）があるときは、通常のテキストコピーを優先し何もしない。無いときだけ、選択行の既存コピー動作を実行する（Rune は `on_input_key` を欄の組み込みコピーより先に呼ぶ）。
  - 対象: クリップボード（`copy-text`。既定動作の設定に関係なく、画像・ファイル・テキストを書き戻す）、スニペット（Ctrl+Enter と同じ `activate_alternate_tx`）、ファイル検索（`copy-file`）、Launcher の計算カード（`calc:copy`）と色カード（主形式）。
  - 対象外: AI 画面・Notes・Settings、Launcher のアプリ等の行（パスのコピーは従来どおり Ctrl+Shift+C）、Ctrl+K / 種類メニュー / 左メニューが開いている間。コピー動作が無ければキーは触らない。
  - ファイル検索の `copy-file` に Ctrl+C を表示用のショートカットとして付けた。
- **メインパレットの「AI に聞く [Tab]」を設定でオン/オフ（DEC-0005 を修正）**: 既定をオフにした。設定キーは `ai.quickAskTab`（`FridaySettings::ai_quick_ask_tab`、既定 `false`）。設定 › AI › 「メインパレットに「AI に聞く」を表示する」。オフのときはピルを出さず、Launcher の Tab も何もしない（従来の「残りの Tab は飲み込む」に落ちる）。オンのときは従来どおり。バックアップは `Kind::Carried`（PC 固有ではない）。`MAIN_PANEL_PARITY.md` K7 の差異は、既定オフのオプトインに変わった。

## DEC-0038: In-UI Glass の「透明度低減」「コントラスト増加」対応と、背景輝度による明暗自動切替の見送り（2026-12-16）

- **決定 1（実装）**: `friday-ui-glass` が OS のアクセシビリティ設定に従う。
  - `window_theme` が `cx.system_reduced_transparency()` と `cx.system_increased_contrast() || cx.system_contrast().is_some()` を `FridayTheme` に載せる（Windows のコントラストテーマは透明度低減も兼ねる）。
  - フラグは `effect_data[1]` のビット列（`GlassFlags`: dark / reduce_transparency / increase_contrast）で各スロットに運ぶ。互換のため `0.0` = 既定テーマ、`1.0` = dark、負値 = 強制 light を維持。`GlassStateProvider` 経由にしなかった理由: 部分ダメージ経路（`draws_own() == false`）を保つため、設定変更でスロット自身の `effect_data` が変わらないと再描画されない。
  - 透明度低減（`rust-glass` `paint.rs` 準拠）: 面の明度範囲を単色の板（light 0.97–1.0 / dark 0.13–0.18）へ寄せ、ブラーを +12pt、本体不透明度を 1 へ、色収差を 0 へ。`Preset::tint_response`（REGULAR/THICK = 1.0、CLEAR = 0.5）で素材ごとの効き方を変える。
  - コントラスト増加: リムを +0.3、`rim_base` を 0.55 以上（全周で連続した縁）、リム幅 ×1.5、ライトの縁取り `edge_def` +0.5（上限 0.9）、影 ×1.5。
- **決定 2（見送り）**: `rust-glass` の「背景輝度を測って小さなガラスの明暗を切り替える」（`stats.wgsl`）は入れない。
  - Friday のガラスは全て、テーマ色の面の上にあり、その上に **テーマ色の文字/アイコン** を Rune が描く（`glass_surface` / `glass_layer` の全 54 箇所を確認）。ガラスだけが反転すると、ライトテーマで暗いガラスの上に暗い文字になる。`rust-glass` はラベル色も `darkness` で切り替えるが、Friday では文字色が `FridayTheme` 固定。
  - 背景が壁紙や画像になるガラスが無い（Acrylic は背景テクスチャに入らない。クリップボードのサムネイルや画像プレビューの上にはガラスを重ねていない）。
  - 計測を CPU に戻す案（`stats.wgsl` + リードバック）は DEC-0006 の「CPU リードバックなし」に反する。
  - 再検討の条件: 画像・タイルの上に重なる、文字を持たないガラスを導入するとき。その場合はシェーダー内で最上位ミップを数点サンプルして（アルファで重み付け、低カバレッジ時はテーマへ戻す）、スロットごとの opt-in ビットで限定する。

## DEC-0039: タイルランチャーの削除と残留コード撤去

- **日付**: 2026-12-19
- **背景**: ユーザー指示により、保守対象の複雑さを減らす目的でタイルランチャー機能を削除し、未使用の残留コードを残さないように整理する。
- **決定**:
  1. `friday-core`: `tile_sizing.rs` を削除。`FridayWindowKind::TileLauncher`、`TileSlot` / `TileSize` / `TileTab`、`BackupCategory::Tiles`、`DesktopDoubleClick` / `place_around_cursor`、タイル関連の設定フィールド・サービス契約・モックを削除（`TileTone` はパレット・AI・設定のバッジ配色として共用しているため維持）。
  2. `friday-backend`: `raw_input/desktop.rs` を削除し、`raw_input.rs` をスニペット展開用のキーボード Raw Input のみに整理（マウス `RIDEV_INPUTSINK` 登録・`DesktopQuery`・`is_physically_down` を撤去）。`storage.rs` / `backup.rs` / `paths.rs` / `catalog.rs` からタイル永続化・バックアップ区分・内蔵項目を削除。`win32.rs` の `browser_executable` / `AssocQueryStringW` / `dpi_at_point` および `file_picker.rs` の `pick_files` / `PICK_FILES_TITLE` を撤去し、`file_picker::pick_folder` へ整理。
  3. `friday-ui`: `windows_view/tiles.rs` を削除。`SettingsCategory::TileLauncher`、`HotkeyTarget::Tiles`、タイル用ステート・キーハンドラ・設定ページ・トークン・関連テストを削除。
  4. `friday-app`: タイルランチャーウィンドウ生成・開閉・トレイ項目・ホットキー・ヘッドレスシーン、`shared_backend.rs` のタイル同期、`activation.rs` の `on_grid_resize` / `mouse_button_down` を削除。

## DEC-0040: Rune 最新追従・`vendor/rune` 廃止・追従性重視の境界設計（2026-12-19）

- **決定**: `anomalyco/rune` を `5cbe0f9c`（2026-11-30）から最新 `dev`（`2c731975d1cebbeee8b65630d6677eca742e483d`, 2026-12-19）へ引き上げ、`vendor/rune`（約 50 万行の独自フォーク）とルート `Cargo.toml` の `[patch.crates-io]` 8 件および外部 `wgpu` 依存を完全廃止した。今後はルート `Cargo.toml` の git `rev` 更新のみで追従可能。
- **独自パッチ棚卸し結果**:
  - 透明ウィンドウの `VideoLayers` idle ループ修正（DEC-0008）・`give_back(true)` での CPU インスタンス解放は上流に取り込み済みのため廃止。
  - ブラウザ URL ドロップは DEC-0039 のタイルランチャー削除により呼び出し元ごと不要化。
  - 非表示時の GPU リソース解放は `UiGlassCompositor::trim_caches(CacheTrim)`（上流公式フック）と各二次ウィンドウの `release_gpu_when_closed` / `release_gpu_when_hidden` で吸収。
- **追従性・破壊的変更耐性の設計**:
  - `friday-ui-glass`: 外部 `wgpu` 依存を廃し `rune::wgpu`（直接 DX12 `rune-gpu` 互換 API）へ統一。`CacheTrim` は `_ => false` で将来の `#[non_exhaustive]` 拡張に備えた。
  - `friday-ui`: `crates/friday-ui/src/rune_compat.rs` を新設し、`windows-gnu` 向けランタイムフック初期化（`ensure_runtime_hooks()`）および今後の Rune API 互換吸収境界を一元化。
  - `friday-app`: `#[non_exhaustive]` 化した `WindowOptions` を `glass_window_options(...)` ビルダーヘルパーに集約し、`OverlaySpec` もチェーンビルダーへ移行して将来のフィールド追加によるコンパイル破壊を防止。
- **Windows GNU ツールチェーン固有の回避策**: 上流 `host_hooks_bootstrap.rs` が `all(target_os = "windows", not(target_env = "msvc"))` に対して `.CRT$XCU` ではなく `.init_array` を指定しており起動時自動登録が発火しないため、`main()` と UI テストハーネスで idempotent な `friday_ui::rune_compat::ensure_runtime_hooks()`（`rune::ensure_el_hooks()`）を明示呼び出ししてフォークなしで回避。
- **有効化した上流最適化 feature**: 直接 DX12 `rune-gpu`、`retained-paint`、`partial-damage`、`uber-shaders`、`layer-effects`、`virtual-list`、`cpu-boot`、`wgsl-compiler`、`windows-system-material`（`embedded-fonts`・`devtools`・`media`・`web-browser`・`hunspell` 等の重い feature は引き続き無効）。

## DEC-0041: WinShun（MIT License）の設計知見を取り込んだ検索高速化・Windows 地雷対策・安全設計（2026-12-19）

- **参考元・ライセンス**: `LingCore/WinShun`（MIT License, `Copyright (c) 2026 LingCore`）のアーキテクチャおよび `docs/pitfalls/` の知見を参照し、標準ユーザー権限・登録フォルダ走査の既存方針を保ったまま Rust でクリーンルーム独自実装した。NTFS MFT 直接読み取り（要管理者権限/常駐サービス）は対象外とし、必要時に別設計で検討する。
- **実装した改善**:
  1. **遅延生成・アイドル時自動解放の拡張子転置インデックス（`friday-search/src/index.rs`, `ranking.rs`）**: WinShun `SearchAccel::extTable` に着想を得て、ASCII 小文字畳み込み済み拡張子 → エントリ位置スライスの CSR 転置インデックス（`ExtensionIndex`）を `OnceLock` で遅延生成し、`Index::trim_idle()` および索引更新時に自動解放する。`ext:`・種別マクロ（`pic:`/`doc:` 等）付きの検索で全件走査を回避し、単一拡張子ではゼロアロケーションで対象スライスのみ走査する。`memory_report()` にも計上。
  2. **未知・異常タイムスタンプのガード（`friday-search/src/syntax.rs`）**: WinShun `kFirstKnownTime` / `knownTime` に着想を得て、`1980-01-02 00:00:00 UTC`（`315_619_200`）未満のタイムスタンプ（未設定 `FILETIME=0`、Unix エポック `1970-01-01`、DOS エポック `1980-01-01` 等）を「日時不明」として扱い、`dm:` / `dc:` / `da:` 述語に誤一致させない。
  3. **削除済みアプリの壊れた `.lnk` 除外（`friday-backend/src/setup.rs`, `catalog.rs`）**: WinShun `AppCatalog::appTargetGone` に着想を得て、スタートメニュー／デスクトップ走査時に `IShellLinkW::GetPath`（`Resolve` なし）でターゲットを読み、固定ローカルドライブ（`DRIVE_FIXED`）上で Windows が明示的に `ERROR_FILE_NOT_FOUND` / `ERROR_PATH_NOT_FOUND` を返す場合のみ除外する。ネットワーク・リムーバブル・アクセス拒否・仮想/UWP ショートカットは安全側で保持し、HDD スピンアップや誤除外を避ける。
  4. **危険システム操作の学習除外（`friday-backend/src/lib.rs`）**: `sys:shutdown` / `sys:restart` / `sys:sleep` / `sys:hibernate` / `sys:signout` は `record_launch` で使用実績・学習ランキングに記録しないようにし、短いクエリで電源操作が上位に浮上する誤爆リスクを防ぐ。

## DEC-0042: Rune `fe9b5cfd` 追従、In-UI Glass パイプラインの先行コンパイル・ウィンドウ間共有、および Release `opt-level` 是正（2026-12-24）

- **背景**:
  - 上流 `anomalyco/rune` が `fa30b63b` → `fe9b5cfd` の 5 日間で +1,222 コミット（うち 941 件が `perf`）進み、DX12 placed heap 回収・upload slab 動的拡張・Win32 オクルージョン／セッションロック 0Hz 休止・TLS `rest hooks` 等が投入された。
  - 一方、windowless 化（`5af1b92`）で `UiGlassCompositor::prewarm` の呼び出し元が消えていたため、ランチャー表示後の初回ガラス描画時に `GpuResources::new` が UI スレッド上で同期実行され約 190〜198 ms 停止していた。また `Cargo.toml` の `opt-level` 指定が上流 Rune の `release` プロファイルと逆転し、ホット経路 5 クレートが `"z"` に抑えられていた。
- **決定**:
  1. **ガラス不変パイプラインの先行コンパイル＋共有（`crates/friday-ui-glass/src/compositor.rs`）**: 不変のシェーダー・レイアウト・3 本のパイプラインを `SharedPipelines` へ分離し、ガラスなし初回フレームの `draw_ui()` 後に `Frame::gpu_handle()` でワーカースレッドから先行コンパイルする（トレイ待機時の windowless 0 VRAM は維持）。UI スレッドの `thread_local!` に `(DeviceKey, TextureFormat)` キーの `Weak` レジストリを置いてウィンドウ間で共有し、uniform・ピラミッド・f16 パイプラインはウィンドウ単位のまま維持する。最後の保持者が `release_gpu` / `MemoryWarning { all: true }` で解放すると進行中のコンパイルを段階の区切りで中止し最大 2 秒待機する（`MemoryWarning { all: true }` 後は同一デバイスで再 warm しない）。未使用の `prewarm` は削除。
  2. **Release `opt-level` 是正（`Cargo.toml`）**: `rune-motion` / `rune-paint` / `rune-layout` / `rune-shape` / `rune-svg` を `"z"` からワークスペース既定の `3` に戻し、大型の `rune-host` / `rune-shell` / `rune-runtime-a11y` を `"s"` に設定。`rune-cpu-boot`（通知・トースト・フォールバック用途のため上流 `3` とは意図的に差別化）・`rune-markdown`・`rune-highlights` は `"z"` を維持。
  3. **非表示後の 2 回目 `K32EmptyWorkingSet` は不採用**: プロセス外計測（`heap` コマンドなし）で非表示 19.5 秒後も Private WS 4.92 MiB / Commit 146.61 MiB に留まることを確認したため、余計なタイマーは追加しない。
- **結果**: 130 フレーム総合 `encode_ms` max `246.40 → 6.56 ms`（-97.3%）、初回ガラス描画（500 ms 待機後・5 回中央値）`193.5 → 7.14 ms`（完了時 `1.76 ms`）、表示中 Private Commit `191.81 → 163.54 MiB`（-14.7%）、`update_ms` p50 `1.813 ms`、バイナリサイズ（`bench` 付き）`44.02 → 43.65 MiB`。

## DEC-0043: 設定画面の再設計と、一覧の編集・ドロップダウン・削除確認の統一（2026-12-24）

- **背景**: クイックリンク・コマンド・スニペットは追加と削除しかできず、選択式の設定は「押すたびに次の値へ回る」ボタンだった。項目ごとにカードで囲む構成も、階層が読み取りにくかった。
- **決定**:
  1. **一覧の編集**: 3 種の一覧（`settings_view/definitions.rs`）は、行ごとに編集・削除を持ち、編集フォームはその行の位置に開く。保存は既存 ID への上書き。無効なスニペットも一覧に出して編集できる。
  2. **ドロップダウン**: 選択式は `SelectId` + `state/select.rs` + `settings_view/select.rs` の 1 部品に統一する。値を回すだけの `widgets::combo` は削除。開いている間のキー（↑↓・Home/End・Enter・Esc）はドロップダウンが先に受け取る。
  3. **取り消せない操作は確認する**: 一覧の削除と履歴の消去は確認ダイアログを出し、最初のフォーカスは「キャンセル」に置く。
  4. **見た目**: ページ見出し（名前・要約・機能全体のスイッチ）→ 節見出し → 罫線で区切った行、の 3 段にし、カード・グラデーション・ボタンの影をやめる。アクセントは無彩色（`accent_ink` / `on_accent_ink`）、入力欄とボタンの角丸は 7。サイドバーは単色アイコンの平面にする。
- **WinUI 版との差**: 設定画面の配置は WinUI 版に合わせない。設定の保存形式は、追加した `webSearch.customUrl` を除き変えない。

## DEC-0044: ランチャーと Notes の見た目の整理（2026-12-24）

- **背景**: 骨格（64 / 40 の帯、38 px の行、290 px の一覧）は良いので残し、読みにくさの原因だけを直す。設定画面（DEC-0043）・ウィンドウ切り替え・共有部品（`widgets.rs`、確認ダイアログ、HUD）は変えない。
- **決定**:
  1. **行の文字は 400**（`typo::list_title`）: 500 では和文だけ semibold になり、全行が太字に見えて一致箇所（600）が埋もれる。見出しは `list_section`、行末の種別は `list_meta`。
  2. **薄い文字の濃さ**: `FridayTheme::with_legible_inks` をパレットと Notes にだけ適用する。`text_tertiary` が種別・項目名・文字数などの情報を担うため、面に対して約 4.5:1 を目安に上げた。
  3. **左端を揃える**: 検索アイコン・行アイコン・メニューボタンの中心、検索文字・行タイトルの左端を同じ線に置く（`HEADER_PAD` / `HEADER_LEAD` / `HEADER_GAP`）。
  4. **戻るボタンと画面名**: Esc で戻れる場面では検索アイコンの位置に戻るボタンを出し（`can_go_back` / `go_back`）、フッター左に今の画面名を出す。
  5. **ガラスは浮いた操作部だけ**: 計算・色カードと Notes のヘッダーのボタンは平面にする。Quick Look は下の一覧が透けない面にする。
  6. **プレビュー**: 枠を 2:1 にし（16:9 では項目が 3 行で切れた）、「情報」見出しと罫線をやめて 5 項目を収める。和文の多い本文は等幅にしない（`is_prose`。等幅では全角が 2 桁幅になり字間が開く）。
  7. **Notes**: 本文の行送り 18 → 24、ボタンの角丸は円から 6（書式バー 10 / 検索バー 11 で同心）。ごみ箱アイコンの赤は確認ダイアログだけに使う。
- **C# 版との差**: 上記の寸法・配置・ランチャーのプレースホルダー（日本語化）は C# 版に合わせない。

## DEC-0045: Notes のリサイズと、Tinycast 0.23.0 との比較で決めた範囲（2026-12-24）

- **背景**: Notes は `resizable(true)` で最小 440×180 も設定済みだったが、枠なしの窓は全面が `HTCLIENT` になり、マウスでつかめる端がなかった。
- **決定**:
  1. **端の当たり判定は UI 側に置く**: Rune の `El::window_resize` を 4 辺（5 px）と 4 隅（12 px）に置く。`wheel_passes_below` を付け、端の上でもホイールで本文が動くようにする。大きさの保存と復元は既存の `notes-window.json` のまま。
  2. **本文に合わせて高さを自動で変える機能は入れない**: Tinycast にはあるが、窓が勝手に動き、解除用のボタンも要る。
  3. **ランチャーのウィジェットは入れない**（ユーザー指示）。目標は「シンプルかつ高速」。Tinycast にあるという理由だけでは機能を足さない。
- **参照の範囲**: Tinycast は AGPL-3.0 なので、公開ドキュメントとリリースノートで仕様だけを確認し、コードは参照・流用していない。
