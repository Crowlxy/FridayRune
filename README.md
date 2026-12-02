# Friday (Rust / Rune)

Windows 向けのキーボード中心ランチャー＆ユーティリティ集です。C# / WinUI 版 Friday を Rust と [Rune](https://github.com/anomalyco/rune) UI フレームワークで作り直したものです。

## 主な機能

- ランチャー（アプリ・ファイル・設定・計算・単位換算・色変換・Web 検索）
- ファイル検索（独自インデックス、フォルダ掘り下げ、`content:` による本文検索）
- クリップボード履歴、スニペット、クイックリンク、カスタムコマンド
- ノート、タスク、AI（Ollama / ローカル CLI / Web）
- タイルランチャー、ウィンドウスイッチャー、ウィンドウ管理
- GitHub Releases からの自動更新

## インストール

[Releases](https://github.com/Crowlxy/FridayRune/releases) から `friday.exe` をダウンロードして実行します。
新しい版は起動 30 秒後と以後 4 時間おきに確認され、裏で用意されます。再起動すると切り替わります（設定 › 情報）。

## ビルド

必要なもの: Rust stable（`x86_64-pc-windows-gnu`）と MinGW-w64（`dlltool.exe` が `PATH` にあること）。

```powershell
cargo build --release --bin friday
cargo test --workspace
```

## ライセンス

MIT License（[LICENSE](LICENSE)）。同梱フォントなど第三者の素材はそれぞれのライセンスに従います（`assets/fonts/*/OFL.txt`、[migration/THIRD_PARTY_NOTICES.md](migration/THIRD_PARTY_NOTICES.md)）。
