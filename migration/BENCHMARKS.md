# ベンチマーク・比較基準（BENCHMARKS.md）

## 現行版（C# / WinUI 3 + `friday_search.dll`）基準値
出典：`C:\Users\hru00\Desktop\Project\Friday\artifacts\tile-show-baseline1.json`、`docs/search-performance-2026-10-13.md`、`docs/decisions/0196-large-share-background-load.md`

### ウィンドウ表示・メモリ（実測記録）
| 指標 | 現行版実測値 | 備考 |
|---|---|---|
| 初回表示（`firstVisibleMs`） | 204.86 ms | `WM_HOTKEY` → 可視 HWND 検出 |
| 2回目以降中央値（`medianVisibleMs`） | 6.74 ms | 50回計測中央値 |
| 2回目以降 P95（`p95VisibleMs`） | 9.67 ms | 50回計測 P95 |
| アイドル時 Private Memory | 106.34 MB | WinUI 3 + .NET 10 常駐 |
| アイドル時 Working Set | 18.50 MB | `K32EmptyWorkingSet` 返却後 |
| 動作時 Private Memory 中央値 | 107.04 MB | 最大 107.99 MB |
| 動作時 Working Set 中央値 | 106.91 MB | 最大 107.56 MB |
| アイドル時 CPU（1コア換算） | 0.31% | — |
| ハンドル数（アイドル時） | 1,234 | — |

### 検索エンジン（`friday_search`, 既存 Rust クレート実測記録）
| 指標 | 現行版実測値 | 条件 |
|---|---|---|
| 名前検索 `readme` P95 | 5.11 ms | 85万件規模（最適化前 13.29 ms） |
| 小差分更新 P95 | 14.84 ms | 85万件規模（最適化前 87.53 ms） |
| 本文検索（キャッシュ有）P95 | 71.35 ms | 85万件規模（最適化前 166.29 ms） |
| 本文検索（初回）P50 | 327.33 ms | 85万件規模 |
| 大規模共有フォルダ無変更差分 P50 | 5.70 ms | 375万件規模（最適化前 57 ms） |

## 移行版（Rust + Rune）測定結果

### Phase 2（GATE 1 時点・`target\release\friday.exe` 実測、2026-11-30）
計測環境：Windows 11 x86_64 / NVIDIA GeForce GTX 1660 (Driver `32.0.16.1742`, DX12) / `rustc 1.99.0` (`x86_64-pc-windows-gnu`)

| 指標 | Phase 2 実測値 | 備考 |
|---|---|---|
| 実行ファイルサイズ | 100.25 MB（95.61 MiB） | 全11種フォント埋込（約43MB）＋ `tooling`（ヘッドレス検証機能）＋ `segmenter-dictionaries` 含む未 strip バイナリ。Phase 6 の本番ビルドで `tooling` 除外＋strip＋LTO により大幅削減予定 |
| GPU (DX12) 初期化（Headless） | 252 〜 292 ms（中央値 ~273 ms） | 1回のみ（プロセス起動時） |
| 起動直後 Working Set（実機ウィンドウ） | 138.42 MB | 実機 Windows 11 起動4秒後 |
| 静止時 Working Set（実機ウィンドウ） | 124.85 MB | 起動7秒後（`EmptyWorkingSet` 未適用） |
| 静止時 Private Memory（実機ウィンドウ） | 150.27 MB | 11種埋込フォント＋ICU4X辞書＋DX12 GPUリソース込 |
| 静止時 CPU 使用率（3秒間差分） | **0.000 秒（0.0%）** | 静止デスクトップ時は再描画 0 フレーム |
| 起動〜4秒累計 CPU 時間 | 2.406 秒 | 起動時フォント解析・DX12 パイプライン初期化含む |
| 描画インスタンス数（ランチャー検索） | 205 インスタンス / 86 レイアウトノード / 175 グリフ | 60fps 予算（16.67ms）超過 0 フレーム（初回フレーム除く） |

> 注：Phase 2 時点では単体テスト用の `tooling`・全11種フォント・`segmenter-dictionaries` を同梱し、Phase 6 のメモリ最適化（`EmptyWorkingSet`、フォント遅延読込、リリース時 `tooling` 除外、LTO/strip）は未適用です。またヘッドレス初フレーム計測（~2.2s）は毎プロセス起動時の埋込フォント読込＋シェーダー初回コンパイル＋PNG 書き出しを含む値です。
