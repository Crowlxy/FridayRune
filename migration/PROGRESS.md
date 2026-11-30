# 移行進捗ログ（PROGRESS.md）

## 2026-11-21 — Phase 0 完了
- **担当**: Gemini 4 Neon（Lead）、Claude Code (`claude-sonnet-5-5`, Effort: `medium`)、Codex (`gpt-6.2-sol`, Effort: `medium`)
- **成果**:
  - `C:\Users\hru00\Desktop\Project\Friday` の完全調査を完了（全10種ウィンドウ、パレット6モード、設定21分類、全デザイントークン・8種配色、全キーバインド＆IME配慮、Win32/COM/Shell API、SQLite/JSON/Markdown/FSN2 データ互換性、85万〜375万件ベンチマーク基準値、既存スクリーンショット群）。
  - `anomalyco/rune` (`5cbe0f9c...`) および `MasterKPG/rust-glass` (`92ca11a5...`) を `.refs/` に取得・コード調査完了。
  - `C:\Users\hru00\Desktop\Project\fridayrune` に独立 Git リポジトリおよび `migration/` 管理文書一式を作成。

## 2026-11-30 — Phase 1 一時停止チェックポイント
- **完了事項**:
  - WinLibs MinGW-w64（`gcc.exe` 16.2.0 / `dlltool.exe` 2.47 / `as.exe` 2.47）を `%USERPROFILE%\.local\winlibs\mingw64\bin` に導入完了（非管理者・オープンソース）。
  - `assets/` に既存 Friday のフォント・アイコン・ブランド素材・Motion JSON・AI SVG（41ファイル）をコピー完了。
  - ルート `Cargo.toml`（Rune rev `5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1` + `[patch.crates-io]` 8件）と `crates/friday-core/`（全ドメイン型・設定・Esc はしご・展開ばね・計算/単位/色カード・サービス契約・モックバックエンド）を作成完了。
- **一時停止理由**: ユーザー指示により一時停止（実行中だった `.refs/rune` の `hello` ビルドタスクをクリーンに停止済み）。
- **再開ポイント**: `migration/RESUME_HERE.md` を参照し、`hello` ビルド確認＆残クレート作成から即時再開可能。
