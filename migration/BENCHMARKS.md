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
- **Phase 1 PoC**: （検証完了後に追記）
- **Phase 2 UI（GATE 1 提出時）**: （実機起動・CPU/GPU/RAM/VRAM/フレーム時間を実測後に追記）
- **Phase 6 最適化**: （同一データセットでの比較結果を追記）
