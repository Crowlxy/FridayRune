# Friday Native Rust 移行計画（MIGRATION_PLAN.md）

## 移行方針
- **移行元**: `C:\Users\hru00\Desktop\Project\Friday`（HEAD `4527bca` + 作業ツリー調査済み、読み取り専用で保護）
- **移行先**: `C:\Users\hru00\Desktop\Project\fridayrune`（新規 Cargo Workspace、Rust Edition 2024）
- **UI フレームワーク**: `anomalyco/rune`（commit `5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1` に固定）
- **ビルドツールチェーン**: `x86_64-pc-windows-gnu`（既存 Rust `1.99.0` + ユーザー領域 MinGW-w64 GCC/binutils。詳細は `ENVIRONMENT.md`・`DECISIONS.md`）

## Phase 構成とゲート
| Phase | 内容 | 状態 | ゲート |
|---|---|---|---|
| **Phase 0** | 既存実装調査・移行マトリクス・移行管理文書整備 | 完了処理中 | — |
| **Phase 1** | 開発環境整備・Rune 固定・技術検証 PoC（Liquid Glass / IME / Headless / DPI） | 実行中 | — |
| **Phase 2** | **UI 完全再構築（最優先）**・Desktop-aware Liquid Glass・全画面モック統合・実機検証 | 次工程 | **GATE 1（ユーザー承認必須・停止）** |
| **Phase 3** | Windows ネイティブ機能移植（ホットキー・ダブル Ctrl・フォーカス・Shell・アイコン・トレイ・Raw Input 等） | GATE 1 後 | — |
| **Phase 4** | 検索エンジン（`friday_search` `rlib` 再利用）・SQLite クリップボード・スニペット・ノート・設定互換性 | Phase 3 後 | — |
| **Phase 5** | 全機能統合（モック→実処理置換、競合解消、ライフサイクル管理） | Phase 4 後 | — |
| **Phase 6** | 性能最適化（85万件検索・コールド/ウォーム起動・メモリ・フレーム時間比較） | Phase 5 後 | — |
| **Phase 7** | 3 エージェント分担による品質・安全性・回帰監査 | Phase 6 後 | — |
| **Phase 8** | 配布パッケージ・データ移行・最終検証 | Phase 7 後 | **GATE 2（最終承認必須）** |

## Phase 2 実装スコープ（GATE 1 提出対象）
1. **メインパレット**（750×475 / Compact 64px / 1.1x・1.2x 拡大対応、減衰ばね展開）
   - Launcher（アプリ・ファイル・フォルダ・Windows設定・システム操作・Command・Quicklink・引数欄・計算カード・単位換算・色カード・AI に聞く・フォールバック区画・一致文字ハイライト・空状態・はじめに）
   - File Search（左 290px 一覧 + 右 16:9 プレビュー/テキスト/フォルダ内容/情報 + 種類フィルター + `content:` 本文検索スケルトン & マーカー + Quick Look 拡大）
   - Clipboard History（ピン留め/日付区画 + Ctrl+数字ショートカット + テキスト/画像/色/ファイルプレビュー + 種類フィルター）
   - Snippets（左一覧 + 生テンプレート/情報プレビュー + 共有バッジ + 選択肢付き引数）
   - Tasks（チェックボックス・期限・元ノート表示・完了切替）
   - AI / AI Actions（質問・Markdown 回答・状態表示・送信前確認・エラー状態）
   - 操作メニュー（Ctrl+K、検索絞り込み・キーキャップ付き）、確認ダイアログ、HUD
2. **Liquid Glass レンダリング**
   - 物理ベース SDF 屈折・エッジレンズ歪み・8波長/RGB色収差・13タップ Jimenez フロストぼかし・Fresnel スペキュラハイライト・背景輝度適応ティント・滑らかな角丸
   - **Desktop-aware Liquid Glass**: Windows 上で `WDA_EXCLUDEFROMCAPTURE` + DXGI Desktop Duplication / D3D11 による実デスクトップ背景取得＆リアルタイム GPU 屈折（失敗時・Headless 時は安全なフォールバック背景）
3. **付随ウィンドウ / スイッチ可能な画面群**
   - 設定ウィンドウ（900×700、4区画 21分類のサイドバー検索 + 右ペイン：一般・ウィンドウモード見本・配色 8種・インターフェイスサイズ・Liquid Glass 設定・ホットキー欄・各機能ページ・AI プロバイダー管理・情報）
   - ノートウィンドウ（フローティング・Markdown プレビュー/編集・書式バー・ノート切替・Ctrl+F 検索）
   - タイルランチャーウィンドウ（タブ・固定グリッド・小/標準/大・空きマス・ピン留め画鋲・Ctrl+F 検索・ダイアログ）
   - ウィンドウ切り替えオーバーレイ（Alt+Tab スタイルカード一覧）
   - トースト / トレイメニュー / ブランド空状態モーション
4. **ライト・ダークテーマ + 配色 8 種**（Dark: 標準/ミッドナイト/フォレスト/プラム、Light: 標準/ミスト/セージ/ラベンダー）
5. **全バックエンドは明示的モック実装**（`friday-core` の型付きサービス契約 `SearchService`, `PreviewService`, `ActionService`, `WorkspaceService` 越しに分離し、Phase 3-5 で無痛置換可能にする）
