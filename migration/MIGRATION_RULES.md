# Friday Native Rust + Rune 移行ルール（MIGRATION_RULES.md）

本ファイルは Friday の Rust + Rune 移行プロジェクトにおける全エージェント共通ルールである。
元プロジェクト（`C:\Users\hru00\Desktop\Project\Friday`）の `AGENTS.md` / `CLAUDE.md` の制約は本移行に適用しない（仕様・設計意図・過去バグ対策の調査資料としてのみ参照する）。

## 1. 絶対遵守事項
- 元プロジェクト `C:\Users\hru00\Desktop\Project\Friday` は**完全読み取り専用**とし、既存ファイルや未コミット変更（98件）を一切変更・削除しない。
- 最終成果物は C# / .NET / WinUI 3 / WebView2 / Electron に依存しない純 Rust + Rune ネイティブアプリとする。
- 既存機能を無断削除しない。既存ユーザーデータ・設定互換性を破壊しない。
- 推測で動作を語らない。未実装機能を実装済みと報告しない。未実行テストを成功と報告しない。
- 存在しない API / ライブラリ / CLI オプションを捏造しない。警告やテストを隠蔽・無効化しない。
- Git の破壊的操作・ユーザー無許可の Push を行わない。
- Phase 順序を厳守し、GATE 1（Phase 2 完了後）および GATE 2（Phase 8 完了後）は必ずユーザー承認を待つ。

## 2. マルチエージェント役割分担と Effort 上限
- **全エージェント共通 Effort 上限**: `Low` / `Medium` / `High` のみ許可。`xhigh` / `max` / `ultrathink` 等の High 超設定は全面禁止。
- **Gemini 4 Neon（Project Lead）**: 全体統括、アーキテクチャ、共通インターフェース、Rune / Liquid Glass 基盤、統合、最終判断、実装。
- **Claude Code（UI / UX Engineer, `claude-sonnet-5-5`, Effort: Medium〜High）**: デザインシステム、Rune UI コンポーネント、全画面レイアウト、アニメーション、アクセシビリティ、スクリーンショット比較。
- **Codex（Rust / Windows Systems Engineer, `gpt-6.2-sol`, Effort: Medium〜High）**: Windows API / DXGI / D3D11-12 / 画面キャプチャ / 既存 `friday_search` 再利用・統合、並行処理、性能最適化、安全性監査。

## 3. 協調ルール
- タスク委任時は必ず Task ID・目的・対象ファイル・編集可能範囲・編集禁止範囲・前提インターフェース・技術的制約・完了条件・必須テスト・使用モデル・Effort を明示する。
- 同一ファイルの同時編集を禁止する。
- 共通インターフェース変更および `Cargo.toml` 依存追加は Project Lead（Gemini）が管理する。
- 重要変更は作成者と別プロバイダーのエージェントでクロスレビューを実施する。

## 4. Liquid Glass & キャプチャ安全規則
- メイン UI には Acrylic/Mica ではなく **Liquid Glass** を採用する（屈折・光学歪み・エッジレンズ・フロスト・色収差・スペキュラハイライト・背景輝度適応・角丸・リアルタイム GPU 描画）。
- Desktop-aware Liquid Glass に画面キャプチャを用いる場合：
  1. `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` で自ウィンドウの再帰映り込みを防止する。
  2. キャプチャ映像は外部送信・永続保存せず、GPU/メモリ上でウィンドウ領域のみ即時利用して破棄する。
  3. ウィンドウ非表示時はキャプチャを即時停止する。
  4. 保護コンテンツの制約を回避せず、失敗時は安全にフォールバック動作する。
  5. マルチモニター・DPI 差異・GPU デバイスロストに対応する。
