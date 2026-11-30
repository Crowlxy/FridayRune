# 既知の問題・制約・留意事項（KNOWN_ISSUES.md）

## Phase 0 調査で判明した留意事項
1. **元リポジトリの未コミット変更（98件）**: `C:\Users\hru00\Desktop\Project\Friday` の作業ツリー上でオンボーディング画面が改修途中。移行プロジェクトでは元リポジトリを一切変更しない。
2. **MSVC Build Tools 未導入（非管理者環境）**: 本機は `IsAdmin: False` かつ Visual Studio Build Tools 未導入のため、ユーザー領域 MinGW-w64 + `x86_64-pc-windows-gnu` を使用する（DEC-0001）。
3. **Liquid Glass 上のコントラスト管理**: 元デザインの三次文字（ダーク白40%/ライト黒50%）は不透明面でもコントラスト比 3.7〜3.9:1。背景が変動する Liquid Glass 上では背景輝度に応じた適応スクリム・輝度圧縮を導入し、視認性を確保する。
4. **操作メニュー・ダイアログの不透明度**: 元プロジェクト ADR-0143/0056/0175 により、背後の検索結果文字が透けて読めるのを防ぐため高不透明フロストガラスを採用している。Liquid Glass でも同様に高不透明フロスト層を維持する。
5. **Windows ネイティブプレビューハンドラ（Phase 3-4 向け）**: Win32 `IPreviewHandler` の子 HWND は GPU サーフェスより手前に描かれるため、メニューやダイアログ表示中は一時的に隠す設計を継承する必要がある。
6. **既存テストの既知失敗（元リポジトリ）**: `UninstallTests.Cleanup_WaitsForProcessThenRemovesVersionFoldersAndEmptyRoot` は元リポジトリ HEAD 時点で既存失敗が記録されている（ADR-0196）。
7. **ライセンス確認メモ**: `FridayCut.ttf` は開発者自作フォントで個別 LICENSE ファイルなし、`Assets/Ai/*.svg` は LobeHub MIT だがロゴ図柄自体は各社商標（元プロジェクト `docs/licenses.md` に記載済み）。
