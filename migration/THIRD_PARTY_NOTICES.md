# サードパーティライセンスおよび帰属表示（THIRD_PARTY_NOTICES.md）

本移行プロジェクトで使用・参照する OSS およびアセットの出典・ライセンス・採用理由を記録する。

## UI フレームワーク・コアライブラリ
| 名称 | バージョン / コミット | ライセンス | 採用区分 | 採用理由 |
|---|---|---|---|---|
| [anomalyco/rune](https://github.com/anomalyco/rune) | `fa30b63b543c5e8cd92e43e9471b250b3b82e3de` | MIT | ルート `Cargo.toml` で Git rev 固定（直接 DX12 `rune-gpu`・`vendor/rune` 廃止） | ネイティブ GPU 描画・テキスト・IME・アクセシビリティ・Headless PNG 検証・Windows プラットフォーム対応を備えた移行先 UI フレームワーク |
| `rune-light` (anomalyco/rune 内) | 同上 | MIT | 設計・シェーダーアルゴリズム参照 | 物理ベース厚ガラス（Snell 屈折・Cauchy 色収差・Jimenez 13-tap ぼかしピラミッド・GGX）の設計参照 |
| [MasterKPG/rust-glass](https://github.com/MasterKPG/rust-glass) | `92ca11a5902f4804cac4dda4d287b0f44c18914d` | MIT OR Apache-2.0 | アルゴリズム設計参照（直接依存せず） | エッジレンズ・輝度適応ティント・スペキュラリム・コーナーディスパージョンの光学表現を参考にした独自 WGSL 実装 |
| `windows-sys` / `windows` | Cargo.lock 整合版 | MIT OR Apache-2.0 | ライブラリ依存（GPU・ウィンドウ層は Rune 内蔵の `rune-gpu` / `rune-window` / `rune-win32` を利用） | Windows ネイティブ API（DXGI/D3D11/Win32） |

## 既存 Friday から再利用するフォント・アイコン・アセット
| 名称 | ライセンス | 備考 |
|---|---|---|
| Friday Sans UI 3.002 | SIL OFL 1.1 | Inter + Noto Sans CJK 由来（`OFL.txt`, `Inter-OFL.txt`, `NotoSansCJK-OFL.txt` 同梱維持） |
| Friday Mono 5.0 | SIL OFL 1.1 | Iosevka 由来（`OFL.txt` 同梱維持） |
| FridaySymbols-{12,16,20,24,32}.ttf | MIT | Fluent System Icons (Microsoft) サブセット（`LICENSE.txt` 同梱維持） |
| Lobe Icons (`Assets/Ai/*.svg`) | MIT | LobeHub 提供 SVG（`LICENSE.txt` 同梱維持。商標は各権利者に帰属） |
| Friday ブランド素材（`app.ico`, `lockup-h-*`, `Assets/Motion/*.json`, `FridayCut.ttf`） | 開発者個人著作物 | 元プロジェクトと同一アプリの移行として再利用（外部再配布不可） |

## 開発ツールチェーン（アプリ非同梱）
| 名称 | ライセンス | 用途 |
|---|---|---|
| Rust Toolchain (`rustc 1.99.0`) | MIT OR Apache-2.0 | ビルド・テスト・Clippy・rustfmt |
| WinLibs MinGW-w64 (GCC + binutils) | GPL-3.0 with GCC Runtime Library Exception / MinGW-w64 ZPL | `x86_64-pc-windows-gnu` 環境での `psm` ビルドおよび `windows-link` `raw-dylib` 用 `dlltool`/`as`（開発ビルド時のみ） |
