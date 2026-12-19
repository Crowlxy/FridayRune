---
name: verify
description: Verify changes in fridayrune by running workspace tests, clippy, and executing the Friday binary (headless snapshot/tree or live run) on Windows.
---

# Verify fridayrune

Run these checks from the repository root in PowerShell before committing or finishing a task.

## 1. Set MinGW-w64 PATH (required per shell)

```powershell
$env:Path = "$env:USERPROFILE\.local\winlibs\mingw64\bin;" + $env:Path
```

Never run `cargo clean` or delete `target/` (it is a junction to `E:\cargo-target\...`).

## 2. Run automated checks

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
```

If a crate or test fails, fix the root cause or report the exact failing test and output.

## 3. Exercise the app for UI or runtime changes

- For UI / layout / rendering changes, build with the Rune tooling feature and capture a headless snapshot or element tree into the git-ignored `tmp/` directory:

  ```powershell
  cargo run --bin friday --features friday-app/tooling -- --snap tmp/verify.png
  ```

  Inspect the resulting `tmp/verify.png` (or `--tree` output) and verify the changed area renders as expected.

- For interactive, hotkey, search, or backend changes, run the binary (`cargo run --bin friday` or `cargo build --release --bin friday` and launch `target\release\friday.exe`), exercise the changed flow plus at least one error/negative case, and verify standby/close behavior leaves no stuck window or process.

## 4. Report evidence

Include in your final report:
- Exact commands run and their pass/fail status
- Snapshot path or observed runtime output for the changed behavior and negative case
- Any slow, flaky, or skipped check (and why)
