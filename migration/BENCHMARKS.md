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

### Phase 2 改訂版 v3（GATE 1 v3 — Windows 11 ネイティブ「アクリル」外窓 + UI 内 `rust-glass` GPU Glass + 実ばね、`target\release\friday.exe` 実測、2026-12-01）
| 指標 | GATE 1 v2 | GATE 1 v3（UI 内 Glass 追加後） | 備考 |
|---|---|---|---|
| リリース実行ファイルサイズ | 21.76 MB | **21.81 MB** | `+0.05 MB` のみ（初期 100.25 MB 比 **-78.2%**） |
| 起動 1.8 秒時点 Working Set | 109.40 MB (4s) | **115.66 MB**（定常 124.2 MB） | `friday-ui-glass` ミップピラミッド 1 枚分（~6 MB） |
| Headless 120 フレーム CPU (debug) | — | **p50 4.90 ms / p95 5.49 ms**（16.67ms 超過 0/119） | `animating frames 0`, `at-rest frames 119` |
| UI 内 Glass エンコード加算負荷 | — | **`+0.18 ms/frame`**（debug `RUNE_FRAME_LOG` 実測） | `encode 0.28ms → 0.46ms`（Release ではサブ 0.1ms） |
| 自動テスト件数 | 31 件 | **43 件全合格** | `friday-core` 9 / `friday-ui-glass` 2 / `friday-ui` 32 |

> **実機プロファイリング所見（Phase 3 最適化対象）**：`RUNE_FRAME_LOG` 計測にて、起動直後（0〜2 秒）は完全にアイドル（`animating: false`, 0 フレーム）だが、起動 2.08 秒後に Rune Windows 側の `video_layers.opaque_due`（`any_host.rs:437`）が 1 回発火した後、可視・透明ウィンドウ状態で `animating: true` になり続ける現象（`UiGlassCompositor`・`quick-ai-glass` の有無によらず発生）を確認した。Phase 3 のトレイ常駐・非表示化および Win32 ウィンドウライフサイクル統合時に、非表示時の完全休止＋`K32EmptyWorkingSet` とあわせて根本解消する。

### Phase 2 改訂版 v5（GATE 1 v5 — メモリ最適化・`WindfoilChromium` 鮮鋭化・実オーバーシュートばね、`target\release\friday.exe` 実測、2026-12-01）
| 指標 | GATE 1 v4（最適化前） | GATE 1 v5（最適化後） | 改善幅 |
|---|---|---|---|
| タスクマネージャー「メモリ」（`WorkingSetPrivate`） | 69.09〜72.24 MB（他 PC 環境では ~200 MB 報告） | **8.10〜8.34 MB**（表示中・定常 5 秒時点） | **-88.5%**（`K32EmptyWorkingSet`＋4 MiB GPU ブロック） |
| 合計 Working Set（`WorkingSet64`） | 124.96〜144.95 MB | **15.64〜17.02 MB**（表示中） | **-88.3%**（現行 Friday 非表示待機時 18.50 MB 以下） |
| Private Commit（`PrivateMemorySize64`） | 161.37〜171.41 MB | **140.73〜149.54 MB** | **-21.9 MB**（`GpuMemoryPolicy::Manual(4 MiB)`＋DirectWrite COM 廃止） |
| リリース実行ファイルサイズ | 21.81 MB | **21.81 MB**（22,872,576 B） | 変化なし（外部 DLL 依存 0） |
| 自動テスト件数 | 43 件 | **44 件全合格** | `friday-core` 9 / `friday-ui-glass` 2 / `friday-ui` 33 |

### Phase 3〜4 統合後に実施する旧 Friday vs 新 Friday 実数値ベンチマーク計画
GATE 1 承認後、実検索インデックス（`friday_search` rlib）・SQLite クリップボード・Win32 シェルを統合した段階で、現行 C# Friday と新 Rust+Rune Friday を同一マシン・同一データセット（85 万〜375 万件ファイルインデックス）で以下の実測比較を実施し、徹底的に最適化する：
1. **起動・初回表示レイテンシ**（`WM_HOTKEY` → 可視 HWND / 初フレーム描画）
2. **2 回目以降トグル表示レイテンシ**（中央値 / P95 — 現行 `6.74ms / 9.67ms` を大幅更新目標）
3. **検索レイテンシ**（1 文字入力〜結果描画完了：日本語・英語・ワイルドカード・プレフィックス、P50 / P95 / P99）
4. **インデックス読込・更新スループット**（FSN2 ロード、USN / SMB 差分更新）
5. **メモリフットプリント**（待機中・表示中・大量結果スクロール時の Working Set / Private Memory）
6. **アイドル時 CPU / GPU 使用率**（完全 0.0% 維持）
