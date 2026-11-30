# 既知の問題・制約・留意事項（KNOWN_ISSUES.md）

## Phase 0 調査で判明した留意事項
1. **元リポジトリの未コミット変更（98件）**: `C:\Users\hru00\Desktop\Project\Friday` の作業ツリー上でオンボーディング画面が改修途中。移行プロジェクトでは元リポジトリを一切変更しない。
2. **MSVC Build Tools 未導入（非管理者環境）**: 本機は `IsAdmin: False` かつ Visual Studio Build Tools 未導入のため、ユーザー領域 MinGW-w64 + `x86_64-pc-windows-gnu` を使用する（DEC-0001）。
3. **Liquid Glass 上のコントラスト管理**: 元デザインの三次文字（ダーク白40%/ライト黒50%）は不透明面でもコントラスト比 3.7〜3.9:1。背景が変動する Liquid Glass 上では背景輝度に応じた適応スクリム・輝度圧縮を `glass.wgsl` に組み込み視認性を確保している。
4. **操作メニュー・ダイアログの不透明度**: 元プロジェクト ADR-0143/0056/0175 に従い、`MARK_POPOVER_GLASS` で高不透明フロスト層を維持し背後の文字が透けて読めるのを防いでいる。
5. **Windows ネイティブプレビューハンドラ（Phase 3-4 向け）**: Win32 `IPreviewHandler` の子 HWND は GPU サーフェスより手前に描かれるため、メニューやダイアログ表示中は一時的に隠す設計を Phase 3-4 で継承する。
6. **既存テストの既知失敗（元リポジトリ）**: `UninstallTests.Cleanup_WaitsForProcessThenRemovesVersionFoldersAndEmptyRoot` は元リポジトリ HEAD 時点で既存失敗が記録されている（ADR-0196）。
7. **ライセンス確認メモ**: `FridayCut.ttf` は開発者自作フォントで個別 LICENSE ファイルなし、`Assets/Ai/*.svg` は LobeHub MIT だがロゴ図柄自体は各社商標（元プロジェクト `docs/licenses.md` に記載済み）。

## Phase 1〜2（GATE 1 時点）の既知制約・確認事項
8. **自動化セッション上の DXGI Desktop Duplication 実機検証制限**:
   - エージェント実行時のバックグラウンドセッションでは Windows セキュアデスクトップ / 非対話セッション扱いとなり、`IDXGIOutput1::DuplicateOutput` が `E_ACCESSDENIED (0x80070005)`、GDI `CopyFromScreen` も無効ハンドルを返した。
   - この状況でもクラッシュせず安全に手続き型背景（`BackdropStatus::ProceduralFallback`）へフォールバックすることを確認済み。
   - **ユーザーご自身の通常デスクトップ環境で `friday.exe` を直接起動した際のリアルタイム背面屈折（`LiveDesktopCapture`）確認を GATE 1 テストチェックリストに含めています。**
9. **HDR ディスプレイ形式の未対応（Phase 2 時点）**:
   - `desktop_win32.rs` は SDR（`BGRA8_UNORM` / `BGRA8_UNORM_SRGB` / `RGBA8_UNORM`）をサポート。Windows HDR 有効時（`R16G16B16A16_FLOAT` 等）は安全にエラーを返し手続き型背景へフォールバックする。HDR トーンマッピング対応は Phase 3 以降の改善候補。
10. **コンパクトモード時の下側透明領域のクリック透過**:
    - 現在は `750×475` ウィンドウ内の先頭 `64px` をコンパクトバーとして描画しているため、下側の透明領域にウィンドウ当たり判定が残る。Phase 3 の Win32 ウィンドウ連携（高さ同期またはクリックスルー領域制御）で解消予定。
11. **ウィンドウ単位での分離表示**:
    - Phase 2（GATE 1 プレビュー版）では 1 つのネイティブウィンドウ内で `Palette` / `Settings` / `Notes` / `TileLauncher` / `WindowSwitcher` を自動リサイズしつつ切り替えて確認できる構成としている。実運用での独立マルチウィンドウ（同時表示・個別ホットキー・トレイ常駐）は Phase 3 で実装する。
12. **Phase 2 バイナリサイズ（約 100 MB）**:
    - GATE 1 検証用に Rune `tooling`・デバッグ情報なし未 strip バイナリ・全 11 種埋込フォント・`segmenter-dictionaries` を含んでいるため。Phase 6 で `tooling` 除外・LTO・strip・フォント最適化によりスリム化予定。
