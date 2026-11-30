# エージェントタスク管理（AGENT_TASKS.md）

全エージェント Effort 上限：**High**（`xhigh` / `max` / `ultrathink` 禁止）。

| Task ID | Phase | 担当エージェント | モデル | Effort | 内容 | 状態 |
|---|---|---|---|---|---|---|
| `P0-LEAD-01` | Phase 0 | Gemini 4 Neon | `gemini-4-neon` | `high` | 環境・リポジトリ確認、Rune/rust-glass 実コード調査、移行文書・マトリクス整備 | **完了** |
| `P0-UI-01` | Phase 0 | Claude Code | `claude-sonnet-5-5` | `medium` | 既存 Friday 全UI・デザインシステム・アニメーション・アセット・スクショ完全棚卸し | **完了** |
| `P0-SYS-01` | Phase 0 | Codex | `gpt-6.2-sol` | `medium` | 既存 Friday C#/Rust 責務・Win32/COM/FFI・データ互換性・性能基準・モック契約調査 | **完了** |
| `P1-ENV-01` | Phase 1 | Gemini 4 Neon | `gemini-4-neon` | `medium` | MinGW-w64 整備、Rune 固定、hello ビルド検証、PoC 作成・sRGB 修正・初回コミット (`554acf3`) | **完了** |
| `P1-GLASS-01` | Phase 1 | Codex | `gpt-6.2-sol` | `high` | Windows DXGI Desktop Duplication 実装（GATE 1 フィードバックにより `DEC-0006` でネイティブ Acrylic へ方針転換・履歴保存） | **完了（方針転換済）** |
| `P2-UI-01` | Phase 2 | Claude Code | `claude-sonnet-5-5` | `high` | Friday 全画面 UI 再構築（初回 GATE 1 コミット `9727710`） | **完了** |
| `P2-UI-02` | Phase 2 改訂 | Claude Code | `claude-sonnet-5-5` | `high` | Tinycast 風フル刷新（ユーザー指示「パレット外枠 UI は今のまま」により即キャンセル） | **キャンセル** |
| `P2-UI-03` | Phase 2 改訂 | Claude Code | `claude-sonnet-5-5` | `high` | パレット外枠維持＋Windows 11 ネイティブ Acrylic / 不透明切替＋Tinycast 参考の内部 UI 洗練（`ScrollFade` / `Quick AI` / 同心ポップオーバー / アルファランプ）＋テスト 22 件 | **完了** |
| `P2-SLIM-01` | Phase 2 改訂 | Gemini 4 Neon | `gemini-4-neon` | `high` | 43MB 埋込 CJK フォント撤去（DirectWrite 化）、`friday-glass` 撤去、`windows-system-material` 有効化、thin LTO/strip、RAM・exe 再計測、全 14 シーン目視確認 | **完了** |
| `GATE-1-v2` | GATE 1 | ユーザー確認 | — | — | Windows 11 Acrylic・軽量化・内部 UI 洗練の実機確認 → 追加要望 5 点受領 | **改訂反映済** |
| `P2-GLASS-02` | Phase 2 v3 | Gemini 4 Neon | `gemini-4-neon` | `high` | 軽量 UI 内 GPU Glass (`friday-ui-glass`) 新規作成（知覚 sRGB・C1 滑らか法線・透過アルファ保持・隔離レイヤー UV 修正）＋ラベル「アクリル」統一＋`draws_own=false` 最適化 | **完了** |
| `P2-UI-OPUS-01` | Phase 2 v3 | Claude Opus | `claude-opus-5-5` | `high` | UI 全要素への `rust-glass` 準拠 Glass 適用（THICK/REGULAR/CLEAR）＋解析解 `DampedSpring` によるコンパクト 64↔475px 実ばね実装＋テスト 32 件＋11 シーン検証 | **完了** |
| `GATE-1-v3` | GATE 1 | ユーザー確認 | — | — | 「アクリル」外窓＋UI 内 `rust-glass` 品質 Glass＋コンパクトばねの実機確認＆Phase 3 進行承認待ち | **承認待ち** |
