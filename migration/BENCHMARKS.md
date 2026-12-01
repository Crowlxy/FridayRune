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

### Phase 3 検索最適化（2026-12-01）

現行の FSN2 スナップショットを読み取り専用で複製して計測した。スナップショットは 307,489 件、20,605,891 B。SHA-256 は `78fceb83b9e05cbe24da7970d1e3d22e70c651386a1d6595878811ae63e24138`。同じ複製に変更前後の release ベンチを 3 組交互に実行した。各クエリは 21 回、最大 200 件。表は各実行で得た p50・p95 の中央値。

| スナップショット指標 | 変更前 | 変更後 |
|---|---:|---:|
| 読み取り | 6.47 ms | 6.73 ms |
| デコード | 34.06 ms | 34.45 ms |
| インデックス構築 | 300.54 ms | **120.56 ms** |
| 合計 | 341.19 ms | **162.17 ms** |
| ヒープ（10⁶ B） | 59.28 MB | 59.28 MB |

| クエリ | 結果数 | p50 前 → 後 (ms) | p95 前 → 後 (ms) | 一致した結果ハッシュ |
|---|---:|---:|---:|---|
| `見積` | 15 | 1.24 → 1.35 | 1.38 → 1.56 | `dd5c101ebd820402` |
| `friday` | 200 | 1.48 → 1.18 | 1.60 → 1.26 | `2dd078e262ed3175` |
| `settings` | 200 | 1.62 → 1.46 | 1.78 → 1.65 | `e8c2a8f5a9436df7` |
| `*.rs` | 200 | 2.00 → 2.07 | 2.14 → 2.24 | `33b9b163bae8ff8c` |
| `ext:md` | 200 | 1.46 → 1.59 | 1.60 → 1.88 | `c1c892f126f9bf8c` |
| `pdf` | 200 | 4.18 → 3.70 | 4.72 → 4.29 | `728eed3976a9b66d` |
| `desktop` | 200 | 1.49 → 1.13 | 1.67 → 1.26 | `3486ffad87f8b6e2` |
| `cargo` | 200 | 1.83 → 1.47 | 1.89 → 1.77 | `947d3c8d78f7a265` |
| `friday rune` | 25 | 2.32 → 2.23 | 2.79 → 2.31 | `ad3b20ea3943c284` |
| `C:\Users\hru00` | 200 | 4.54 → 4.26 | 5.36 → 4.99 | `79e8da673ed02247` |

上表の 10 ハッシュは、同じ入力を使った前後各 3 実行ですべて一致した。先行計測は 307,478 件で、現行コピーでは変更前から `*.rs`（先行 `a9d9715a8498a024`）、`cargo`（`981c372adc11efde`）、`friday rune`（`ec7e15d51192a0a4`）が異なる。先行時点のスナップショットでの再照合は未実施。

- ASCII のファイル・フォルダ名を文字列領域へ直接格納し、別名生成時の一時割り当てを省略した。工程計測で名前・別名の準備は 244.896 → 42.411 ms、ID 表は 51.612 → 43.944 ms、重複エイリアス表は 43.002 → 32.676 ms。
- ASCII の部分列照合は `memchr` で次の一致位置へ進む。プロファイルの `pdf` 照合の p50 は、ワーカースレッドの累計で 14.700 → 10.986 ms。
- パスの連続一致は部分列走査を省略する。ASCII 親パス内で確定した一致は同じ親の項目に再利用する。プロファイルのパス構築は 11.325 → 7.232 ms、照合は 68.894 → 49.554 ms（ワーカースレッド累計の p50）。時計計測を有効にした工程値と上表の通常ビルドのレイテンシは別計測。

### Phase 3 トレイ待機と配布サイズ（2026-12-01）

Windows x64（ビルド 26300）で `target\release\friday.exe` を起動。元のスナップショット、`settings.json`、`tiles.json` を読み取り専用のコピーとして `FRIDAY_DATA_DIR` に配置した。データベースは隔離先に新規作成した。新版は PID 6248。起動 4.019 秒と 5.998 秒にトレイウィンドウが存在し、パレットが非表示であることを確認した。メモリは Win32 `PROCESS_MEMORY_COUNTERS_EX2` の値。旧版の当日基準値は依頼時の記録を使用した。 [Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex2)

| 指標 | 旧 C# 当日基準 | 旧 C# 同時採取 | 新 Rust + Rune 4 秒 | 新 Rust + Rune 6 秒 |
|---|---:|---:|---:|---:|
| WorkingSetPrivate (MiB) | 133.96 | 133.39 | **0.36** | **1.30** |
| WorkingSet64 (MiB) | 173.35 | 172.79 | **1.11** | **3.59** |
| Private Commit (MiB) | 238.36 | 238.44 | **158.41** | **158.44** |
| ハンドル | 1,509 | 1,498 | **486** | **488** |
| スレッド | 74 | 73 | **27** | **28** |
| 累計 CPU 時間 (s) | — | 914.734375 → 914.750000 | 0.718750 | 0.718750 |
| 4〜6 秒の CPU 時間差 (s) | — | 0.015625 | **0.000000** | 同区間 |
| 配布物 | 596 ファイル / 274.06 MB | — | **1 ファイル / 25.00 MiB** | 同一バイナリ |

新版の生の値は 4 秒で Private WS **376,832 B**、総 WS **1,159,168 B**、Private Commit **166,105,088 B**、6 秒で **1,368,064 B**、**3,760,128 B**、**166,137,856 B**。同時採取した旧版は 4.043 秒と 6.001 秒でそれぞれ **139,870,208 B**、**181,182,464 B**、**250,019,840 B**。CPU 差分は 1 論理コア換算で新版 0.00%、旧版 0.80%。表示中のメモリや GPU 使用率はこの比較に含めていない。

隔離した実データのバックエンドスモークでは、インデックスと手動項目の合計 307,604 件を 883.1165 ms で確認し、`見積` 15 件とタイル 1 タブを読み込んだ（debug ビルド）。リリースでは旧版が使用中の `Alt+Space`、`Alt+F`、`Alt+C`、`Alt+S` の競合を検出した。新版の二重起動は終了コード 0 で終了し、主プロセスのパレットが表示された。計測に使った新版プロセスだけを終了し、複製入力 3 ファイルの前後 SHA-256 が一致することを確認した。

リリース実行ファイルは **26,219,008 B**。`objdump -p` の PE インポートは Windows 標準 DLL 35 種、第三者 DLL 0 件。`G:\マイドライブ\friday.exe` の SHA-256 はビルド元と一致した。

```text
FD4C2F5DB6E6AFE59EB89A9F5D26094507782D6E6123A28F98B574877864666E
```

### Phase 4 以降の実数値ベンチマーク計画
GATE 1 承認後、実検索インデックス（`friday_search` rlib）・SQLite クリップボード・Win32 シェルを統合した段階で、現行 C# Friday と新 Rust+Rune Friday を同一マシン・同一データセット（85 万〜375 万件ファイルインデックス）で以下の実測比較を実施し、徹底的に最適化する：
1. **起動・初回表示レイテンシ**（`WM_HOTKEY` → 可視 HWND / 初フレーム描画）
2. **2 回目以降トグル表示レイテンシ**（中央値 / P95 — 現行 `6.74ms / 9.67ms` を大幅更新目標）
3. **検索レイテンシ**（1 文字入力〜結果描画完了：日本語・英語・ワイルドカード・プレフィックス、P50 / P95 / P99）
4. **インデックス読込・更新スループット**（FSN2 ロード、USN / SMB 差分更新）
5. **メモリフットプリント**（待機中・表示中・大量結果スクロール時の Working Set / Private Memory）
6. **アイドル時 CPU / GPU 使用率**（完全 0.0% 維持）
