# アーキテクチャ設計（ARCHITECTURE.md）

## 設計原則
1. **責務の明確な分離**: UI（Rune 依存）とドメイン/バックエンド（純 Rust）と OS 統合（Win32/DXGI）を分離し、検索エンジンや設定ロジックが Rune に依存しない構造にする。
2. **過剰分割の回避**: 必要最小限かつ境界が明確な Cargo Workspace クレート構成とする。
3. **Rune 拡張の局所化**: Rune 本体の Fork は避け、`Compositor<S>`・`El::effect`・`NativeSurface` による薄い拡張層（`friday-glass`）として Liquid Glass を実装する。

## Cargo Workspace 構成案（Phase 1〜5 共通骨格）
```text
fridayrune/
├─ Cargo.toml                 # Workspace root + Rune [patch.crates-io] pin + Cargo.lock
├─ assets/                    # 再利用アセット（Friday Sans UI / Friday Mono / FridaySymbols / FridayCut / Motion JSON / AI SVG / Brand PNG）
├─ migration/                 # 移行管理文書群
└─ crates/
   ├─ friday-core/            # 純 Rust: 共通ドメイン型、サービス契約トレイト(Search/Preview/Action/Workspace)、
   │                          #         パレット状態機械(Escはしご/コンパクト展開ばね)、計算機・単位換算・色解析、設定モデル、モックバックエンド
   ├─ friday-glass/           # Liquid Glass GPU レンダリング層:
   │                          #   - WGSL 物理ベース屈折・色収差・Jimenez 13-tap ぼかしピラミッド・Fresnel リム・輝度適応ティント
   │                          #   - Desktop-aware 背景キャプチャ (Windows DXGI Desktop Duplication + WDA_EXCLUDEFROMCAPTURE)
   │                          #   - Headless / キャプチャ不可時の安全なフォールバック背景
   ├─ friday-ui/              # Rune UI 層:
   │                          #   - Design System (Theme / 8種配色 / Typography / Glyphs / Keycap / Motion)
   │                          #   - パレット全モード (Launcher / FileSearch / Clipboard / Snippets / Tasks / AI)
   │                          #   - 設定ウィンドウ (4区画21分類・検索・見本ピッカー・ホットキー欄)
   │                          #   - ノートウィンドウ / タイルランチャー / ウィンドウ切り替え / メニュー / ダイアログ / HUD / トースト
   ├─ friday-win32/           # (Phase 2: 最小 HWND/キャプチャ除外補助 → Phase 3+: ホットキー/Raw Input/Shell/アイコン/トレイ/DWM/COM)
   ├─ friday-search/          # (Phase 4: 元プロジェクト search/ クレートを rlib として直接再利用・統合)
   └─ friday-app/             # 実行バイナリ (`friday.exe`) + Headless 検証 (`--snap`, `--tree`, `--script`, `--scene`)
```

## Phase 2 モック境界（Codex P0-SYS-01 + Gemini 設計統合）
- `SearchService`: 世代番号付き検索要求・遅延/取消・空状態・ローディング/スケルトン・共有切断の再現
- `PreviewService`: テキスト（本文検索ハイライト付き）・フォルダ一覧・画像・色・ファイル詳細情報・ネイティブプレビューフォールバック
- `ActionService`: コンテキスト別アクション一覧・確認ダイアログ要求・実行結果（成功/失敗/HUD通知）
- `WorkspaceService`: 設定（テーマ/配色/ウィンドウモード/拡大率/Liquid Glass パラメータ）・ノート・タスク・スニペット・タイル・クリップボード履歴・AI会話のインメモリ状態管理

## Liquid Glass パイプライン設計
1. **Desktop Backdrop 取得（実機 Windows）**:
   - Friday のウィンドウ HWND に Rune 標準の `exclude_from_capture(true)`（`WDA_EXCLUDEFROMCAPTURE`）を設定し、自ウィンドウがキャプチャに映り込まないことを OS レベルで保証する。
   - `IDXGIOutputDuplication`（D3D11）を用いてデスクトップフレームから Friday ウィンドウの物理矩形（+ベベル余白）のみを低オーバーヘッドで取得し、ウィンドウ非表示時は即座に停止する。
   - GPU/メモリ上の一時テクスチャとしてのみ使用し、ディスク保存・外部送信は一切行わない。
   - キャプチャ失敗・DRM 保護領域・Headless 実行時は、明示的なデスクトップ背景プレビュー（または合成アンビエント背景）へ安全にフォールバックし、現在の動作モードを診断情報として公開する。
2. **GPU 屈折＆合成パス（`friday-glass` via Rune `Compositor<S>`）**:
   - Pass 1: 背景テクスチャから 13 タップ Jimenez ダウンサンプルピラミッド（5段）を生成。
   - Pass 2: Liquid Glass フラグメントシェーダー（SDF 連続角丸 + ベベル断面法線 + Snell 屈折 + Cauchy 色収差 + 4x ロテートグリッド SSAA ベベル + ピラミッド B-spline フロストぼかし + 背景輝度サンプリングによる適応コントラスト調整 + Fresnel スペキュラリムハイライト + Friday 8種配色ティント）。
   - Pass 3: Rune の `Renderer` で UI 要素・テキスト（DirectWrite / Windfoil）・グリフ・ホバー/選択面・操作メニュー（高不透明フロストガラス）を合成描画。
