# エージェントタスク管理（AGENT_TASKS.md）

全エージェント Effort 上限：**High**（`xhigh` / `max` / `ultrathink` 禁止）。

| Task ID | Phase | 担当エージェント | モデル | Effort | 内容 | 状態 |
|---|---|---|---|---|---|---|
| `P0-LEAD-01` | Phase 0 | Gemini 4 Neon | `gemini-4-neon` | `high` | 環境・リポジトリ確認、Rune/rust-glass 実コード調査、移行文書・マトリクス整備 | 完了 |
| `P0-UI-01` | Phase 0 | Claude Code | `claude-sonnet-5-5` | `medium` | 既存 Friday 全UI・デザインシステム・アニメーション・アセット・スクショ完全棚卸し | **完了** |
| `P0-SYS-01` | Phase 0 | Codex | `gpt-6.2-sol` | `medium` | 既存 Friday C#/Rust 責務・Win32/COM/FFI・データ互換性・性能基準・モック契約調査 | **完了** |
| `P1-ENV-01` | Phase 1 | Gemini 4 Neon | `gemini-4-neon` | `medium` | MinGW-w64 整備、Rune 固定、hello ビルド検証、PoC 作成・全項目実機/Headless 検証 | **進行中** |
| `P1-GLASS-01` | Phase 1 | Codex | `gpt-6.2-sol` | `high` | Windows Desktop-aware 背景キャプチャ（DXGI Desktop Duplication + `WDA_EXCLUDEFROMCAPTURE` + マルチモニター/DPI）技術検証・実装 | 次工程 |
| `P2-DS-01` | Phase 2 | Claude Code | `claude-sonnet-5-5` | `high` | Friday Design System + パレット/設定/ノート/タイル/スイッチャー UI 実装 | 予定 |
| `P2-REV-01` | Phase 2 | Gemini / Claude / Codex | 各担当 | `medium` | Phase 2 クロスレビュー（UI品質・GPU/Win32安全性・統合・スクショ比較） | 予定 |
