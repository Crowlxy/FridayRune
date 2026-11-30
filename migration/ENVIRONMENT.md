# 開発環境仕様（ENVIRONMENT.md）

確認日：2026-11-21

## ホスト環境
- **OS**: Windows 11 (x86_64)
- **実行権限**: 標準ユーザー（`IsAdmin: False`）
- **GPU**: NVIDIA GeForce GTX 1660（Driver `32.0.16.1742`、VRAM 4 GB、DX12 / Vulkan / wgpu 対応）

## ツールチェーン状況
| ツール | 状態 | パス / バージョン | 備考 |
|---|---|---|---|
| Git | 導入済 | `C:\Program Files\Git\cmd\git.exe` | longpaths 有効化推奨 |
| Rustup / Rustc / Cargo | 導入済 | `rustc 1.99.0 (b940084d7 2026-09-28)` | default: `stable-x86_64-pc-windows-gnu` |
| rustfmt / clippy / rust-src | 導入済 | `stable-x86_64-pc-windows-gnu` コンポーネント | — |
| Visual Studio C++ Build Tools | **未導入** | — | 非管理者権限かつ商用ライセンス制約（元プロジェクト ADR-0001） |
| Windows SDK (MSVC Libs) | **未導入** | — | 同上 |
| MinGW-w64 GCC + binutils | **導入済（ユーザー領域）** | `%USERPROFILE%\.local\winlibs\mingw64\bin` | 公式 WinLibs リリース（`gcc` 16.2.0 / `dlltool` 2.47 / `as` 2.47）。`psm` の C/ASM ビルドおよび `windows-link` `raw-dylib` 用に必須（Rune README 準拠） |
| .NET SDK | 導入済 | `C:\Users\hru00\AppData\Local\Microsoft\dotnet\dotnet.exe` | 現行版比較参照用（移行成果物は非依存） |
| Python | 導入済 | Python 3.14 | 補助スクリプト用 |
| Claude Code / Codex | 利用可能 | T3 Code `delegate_task` 経由（CLI も導入済） | Effort 上限 `High` 厳守 |

## ターゲット選定理由（DEC-0001）
1. 原則第一候補の `x86_64-pc-windows-msvc` を最初に確認した結果、Visual Studio C++ Build Tools および Windows SDK が未導入であり、現在セッションは標準ユーザー権限（非管理者）かつ Visual Studio Build Tools は商用ライセンス条件を伴う。
2. 一方、`stable-x86_64-pc-windows-gnu`（`rustc 1.99.0`）が既に導入済みであり、公式オープンソースの WinLibs MinGW-w64（GCC + binutils `dlltool.exe`/`as.exe`）をユーザー領域へ展開することで、管理者権限・商用ライセンス同意なしで Rune の全依存（`psm`・`windows-link`・`wgpu`・`accesskit_windows` 等）を再現可能にビルドできる。
3. ただし `Cargo.toml` 自体は MSVC / GNU いずれのターゲットでもビルド可能なポータブル設計を維持する。

## Rune ピン固定
- **リポジトリ**: `https://github.com/anomalyco/rune`
- **固定リビジョン**: `5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1`
- **必須 `[patch.crates-io]`**（ワークスペースルート `Cargo.toml` に同一リビジョンで設定）:
  - `wgpu-hal`, `naga`, `winit`, `sctk-adwaita`, `parley_engine`, `accesskit_windows`, `accesskit_macos`, `accesskit_atspi_common`
