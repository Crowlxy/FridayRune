# 既知の問題・制約・留意事項（KNOWN_ISSUES.md）

## Phase 0 調査で判明した留意事項
1. **元リポジトリの未コミット変更（98件）**: `C:\Users\hru00\Desktop\Project\Friday` の作業ツリー上でオンボーディング画面が改修途中。移行プロジェクトでは元リポジトリを一切変更しない。
2. **MSVC Build Tools 未導入（非管理者環境）**: 本機は `IsAdmin: False` かつ Visual Studio Build Tools 未導入のため、ユーザー領域 MinGW-w64 + `x86_64-pc-windows-gnu` を使用する（DEC-0001）。
3. **操作メニュー・ダイアログの不透明度**: 元プロジェクト ADR-0143/0056/0175 に従い、高不透明フロストガラス（`backdrop_blur(18)` + ダーク 0.90 / ライト 0.94）を維持し背後の文字が透けて読めるのを防いでいる。
4. **Windows ネイティブプレビューハンドラ（Phase 3-4 向け）**: Win32 `IPreviewHandler` の子 HWND は GPU サーフェスより手前に描かれるため、メニューやダイアログ表示中は一時的に隠す設計を Phase 3-4 で継承する。
5. **既存テストの既知失敗（元リポジトリ）**: `UninstallTests.Cleanup_WaitsForProcessThenRemovesVersionFoldersAndEmptyRoot` は元リポジトリ HEAD 時点で既存失敗が記録されている（ADR-0196）。
6. **ライセンス確認メモ**: `FridayCut.ttf` は開発者自作フォントで個別 LICENSE ファイルなし、`Assets/Ai/*.svg` は LobeHub MIT だがロゴ図柄自体は各社商標（元プロジェクト `docs/licenses.md` に記載済み）。

## Phase 2 改訂版（GATE 1 v2）の既知制約・確認事項
7. **Windows 11 ネイティブ Acrylic（`windows-system-material`）の動作条件**:
   - Windows 11 Build 22000+ の「透明効果」オン・省電力オフ・通常デスクトップ環境で DWM `HostBackdropBrush` + Acrylic が有効になります。リモートデスクトップ・透明効果オフ・Headless 環境では自動的に高コントラスト半透明フォールバック（alpha 0.94）へ切り替わり文字の視認性を維持します。
8. **表示中の RAM（約 109 MB Working Set / 135 MB Private）の内訳とさらなる削減計画**:
   - 埋込フォント 43 MB と DXGI 第 2 GPU デバイスを撤去したことで実行ファイルは 21.76 MB、起動 CPU は約 5 分の 1 に激減しましたが、GPU ウィンドウ表示中は DX12 ドライバ＋DirectComposition 領域が約 85〜95 MB を占めます。
   - Phase 3 で非表示常駐化・Win32 `K32EmptyWorkingSet`・非表示時 GPU キャッシュ解放を導入し、待機時 Working Set 20〜30 MB 台を目指します。
9. **コンパクトモード時の下側透明領域のクリック透過**:
   - 現在は `750×475` 枠内の上部 `64px` をコンパクトバーとして描画しており、下側透明部分のクリック透過は Phase 3 の Win32 ウィンドウ高さ同期/クリックスルー制御で解消します。
10. **ウィンドウ単位での分離表示**:
    - Phase 2（GATE 1 プレビュー版）では 1 つのネイティブウィンドウ内で `Palette` / `Settings` / `Notes` / `TileLauncher` / `WindowSwitcher` を自動リサイズしつつ切り替える構成。独立マルチウィンドウ・トレイ常駐・グローバルホットキーは Phase 3 で実装します。
