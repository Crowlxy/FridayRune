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
