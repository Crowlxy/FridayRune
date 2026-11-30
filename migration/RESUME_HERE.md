# 再開ガイド（RESUME_HERE.md）

一時停止時点：2026-11-30 22:08 JST（Phase 0 完了、Phase 1 ツールチェーン整備完了・Rune ビルド検証直前）

## 1. 完了済みの状態
- **元プロジェクト保護**: `C:\Users\hru00\Desktop\Project\Friday` は一切未変更（完全読み取り専用）。
- **Phase 0 完了**:
  - Claude Code (`claude-sonnet-5-5`, Effort: `medium`, `P0-UI-01`) による全UI・デザインシステム・アセット・スクショ棚卸し完了。
  - Codex (`gpt-6.2-sol`, Effort: `medium`, `P0-SYS-01`) による C#/Rust 責務・Win32/COM/FFI・データ互換性・性能基準・モック契約調査完了。
  - 管理文書一式（`migration/*.md` 11ファイル）作成済み。
- **参照リポジトリ取得済み**:
  - `C:\Users\hru00\Desktop\Project\fridayrune\.refs\rune` (`5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1`)
  - `C:\Users\hru00\Desktop\Project\fridayrune\.refs\rust-glass` (`92ca11a5902f4804cac4dda4d287b0f44c18914d`)
- **開発ツールチェーン整備完了**:
  - Rust `1.99.0` (`stable-x86_64-pc-windows-gnu`)
  - WinLibs MinGW-w64（`C:\Users\hru00\.local\winlibs\mingw64\bin`）導入・展開・動作確認完了：
    - `gcc.exe` 16.2.0
    - `dlltool.exe` 2.47
    - `as.exe` 2.47
- **新規リポジトリ＆基盤準備済み**:
  - `C:\Users\hru00\Desktop\Project\fridayrune` に `git init` 済み（まだ初回コミット前）。
  - `.gitignore`、ルート `Cargo.toml`（Rune rev `5cbe0f9c...` + 公式 `[patch.crates-io]` 8件設定済み）。
  - `assets/` に既存 Friday のフォント（FridaySansUI / FridayMono / FridaySymbols / FridayCut）・ブランド素材・Motion JSON・AI SVG・ライセンス類（41ファイル）をコピー済み。
  - `crates/friday-core/` 実装完了（`models.rs`, `settings.rs`, `navigation.rs`, `calculator.rs`, `services.rs`, `mock.rs` + 単体テスト）。

## 2. 再開時に最初にやること（順序どおり）
1. **ビルド環境 PATH 設定**:
   ```powershell
   $env:PATH = "$env:USERPROFILE\.local\winlibs\mingw64\bin;$env:PATH"
   ```
   （必要に応じて `.cargo/config.toml` またはビルドスクリプトで明示）
2. **Rune ビルド＆Headless PNG 動作確認（Phase 1 完了）**:
   - `.refs\rune` の `hello` ビルド＆ `--snap` Headless 出力確認。
   - 残りのワークスペースクレート骨組み（`crates/friday-glass`, `crates/friday-ui`, `crates/friday-app`）を作成し、`cargo test --workspace` で `friday-core` 単体テスト＆Rune PoC ビルド・起動・Headless 検証を完了。
   - `Cargo.lock` 生成・初回コミット作成。
3. **Phase 2 並列開発開始（Effort 上限 `High` 厳守）**:
   - **Codex (`gpt-6.2-sol`, Effort: `high`, `P1-GLASS-01`)**: `crates/friday-glass` の Windows Desktop-aware 背景キャプチャ（DXGI Desktop Duplication + `WDA_EXCLUDEFROMCAPTURE` + マルチモニター/DPI + GPU デバイスロスト対応 + 非表示時停止 + 安全フォールバック）。
   - **Gemini 4 Neon（Lead）**: `crates/friday-glass` の物理ベース Liquid Glass WGSL シェーダー（SDF 連続角丸・Snell 屈折・Cauchy 色収差・13タップ Jimenez ピラミッドぼかし・Fresnel スペキュラリム・背景輝度適応ティント）＋ Rune `Compositor<S>` 統合＆アプリ統合（`crates/friday-app`）。
   - **Claude Code (`claude-sonnet-5-5`, Effort: `high`, `P2-DS-01`)**: `crates/friday-ui` の Friday Design System（8種配色・フォント・グリフ・Keycap・モーション）および全 UI 画面（メインパレット6モード・コンパクト展開・操作メニュー・ダイアログ・HUD・設定21分類・ノート・タイル・スイッチャー・空/ローディング/エラー状態）。
4. **Phase 2 検証 → GATE 1 停止**:
   - Headless PNG 生成・要素ツリー検証・スクリプト操作テスト・現行版スクショ比較・実機 Windows 起動・日本語 IME・DPI・実デスクトップ Liquid Glass 屈折・CPU/GPU/RAM 計測。
   - ユーザー承認を得るため **GATE 1 で必ず停止**。
