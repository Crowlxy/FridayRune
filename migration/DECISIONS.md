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
