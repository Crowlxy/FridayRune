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

## 移行版（Rust + Rune）測定結果

### Phase 2 改訂版（GATE 1 v2 — Windows 11 ネイティブ Acrylic + 軽量化後、`target\release\friday.exe` 実測、2026-12-01）
計測環境：Windows 11 x86_64 / NVIDIA GeForce GTX 1660 (Driver `32.0.16.1742`, DX12) / `rustc 1.99.0` (`x86_64-pc-windows-gnu`)

| 指標 | 改訂前（Liquid Glass） | 改訂後（Win11 Acrylic + 軽量化） | 改善幅 |
|---|---|---|---|
| リリース実行ファイルサイズ | 100.25 MB | **21.76 MB**（22,818,304 B） | **-78.3%**（43MB CJK埋込フォント撤去＋tooling分離＋thin LTO＋strip） |
| 起動 4 秒時点 Working Set | 138.42 MB | **109.40 MB** | **-29.0 MB**（現行 Friday 動作時 106.91 MB と同等） |
| 静止時 Private Memory | 150.27 MB | **135.21 MB** | **-15.1 MB**（残余の大半は DX12/NVIDIA ドライバ常駐分） |
| 起動 0〜4 秒累計 CPU 時間 | 2.406 秒 | **0.500 秒** | **約 4.8 倍高速化** |
| 静止時 CPU（4 秒差分） | 0.000 秒（0.0%） | **0.000 秒（0.0%）** | 静止時 0 再描画維持 |
| 初フレーム描画（Headless） | 2,340 ms | **68〜101 ms** | **約 25 倍高速化** |

> 注：表示中の Working Set 約 109 MB の大半（約 85〜95 MB）は DX12 ユーザーモードドライバ（NVIDIA `nvwgf2umx.dll`）＋ DirectComposition スワップチェーンの常駐領域です。Phase 3 のトレイ常駐・非表示化実装時に `K32EmptyWorkingSet`（および Rune の非表示時 GPU キャッシュ解放）を組み合わせることで、現行 Friday のアイドル時 Working Set（18.5 MB）と同等水準まで削減可能です。
