# エージェントタスク管理（AGENT_TASKS.md）

全エージェント Effort 上限：**High**（`xhigh` / `max` / `ultrathink` 禁止）。

| Task ID | Phase | 担当エージェント | モデル | Effort | 内容 | 状態 |
|---|---|---|---|---|---|---|
| `P0-LEAD-01` | Phase 0 | Gemini 4 Neon | `gemini-4-neon` | `high` | 環境・リポジトリ確認、Rune/rust-glass 実コード調査、移行文書・マトリクス整備 | **完了** |
| `P0-UI-01` | Phase 0 | Claude Code | `claude-sonnet-5-5` | `medium` | 既存 Friday 全UI・デザインシステム・アニメーション・アセット・スクショ完全棚卸し | **完了** |
| `P0-SYS-01` | Phase 0 | Codex | `gpt-6.2-sol` | `medium` | 既存 Friday C#/Rust 責務・Win32/COM/FFI・データ互換性・性能基準・モック契約調査 | **完了** |
| `P1-ENV-01` | Phase 1 | Gemini 4 Neon | `gemini-4-neon` | `medium` | MinGW-w64 整備、Rune 固定、hello ビルド検証、PoC 作成・sRGB 修正・初回コミット (`554acf3`) | **完了** |
| `P1-GLASS-01` | Phase 1 | Codex | `gpt-6.2-sol` | `high` | Windows Desktop-aware 背景キャプチャ（DXGI Desktop Duplication + GPU スナップショット + マルチモニタ/DPI/回転/安全解放） | **完了** |
| `P2-UI-01` | Phase 2 | Claude Code | `claude-sonnet-5-5` | `high` | Friday Design System + パレット6モード / 設定全21分類 / Notes / Tiles / Switcher 全 UI 再構築＋単体テスト 17 件 | **完了** |
| `P2-INT-01` | Phase 2 | Gemini 4 Neon | `gemini-4-neon` | `high` | `Rgba16Float` 独立レイヤー対応（動的ユニフォームリング）、`segmenter-dictionaries`、等幅日本語・グリフ修正、全 23 シーン目視比較、実機起動＆RAM/CPU 計測、GATE 1 準備 | **完了** |
| `GATE-1` | GATE 1 | ユーザー確認 | — | — | 実機 UI・Liquid Glass 品質確認＆Phase 3 進行承認待ち | **承認待ち** |
