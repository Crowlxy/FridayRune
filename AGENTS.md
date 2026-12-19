# AGENTS.md — fridayrune

Guide for coding agents (Claude Code, Antigravity, Codex, etc.) working in this repo.

## Environment (Windows)

- Rust toolchain: `stable-x86_64-pc-windows-gnu` (GNU, not MSVC).
- Building crates that need `dlltool` (such as `windows-sys` and `pyo3-ffi`) fails unless MinGW-w64 is on `PATH`.
- MinGW-w64 (WinLibs) is already installed at `C:\Users\hru00\.local\winlibs\mingw64\bin`, and is intentionally not on the persistent `PATH`. Prepend it per command:

  ```powershell
  $env:Path = "$env:USERPROFILE\.local\winlibs\mingw64\bin;" + $env:Path
  ```

- Do not install another MinGW/WinLibs, change the persistent `PATH`, or switch the default toolchain to MSVC without asking.
- PowerShell script execution is disabled, so call `.cmd` shims (`npm.cmd`, `rust-anything.cmd`) instead of `.ps1`.

## `target/` lives on E: (junction)

- `target/` in the main checkout and in T3 worktrees (`C:\Users\hru00\.t3\worktrees\fridayrune\*`) is a junction to `E:\cargo-target\...` (a USB SSD) to keep C: from filling up.
- Never run `cargo clean` and never delete or recreate `target/`, because losing the junction causes the next build to recreate `target/` on C: and fill the disk.
- Do not set `CARGO_TARGET_DIR`, because it moves `target\release\friday.exe` out of its expected path.
- If a build fails because `E:` cannot be found, the USB SSD is disconnected: stop and report it rather than touching `target/`.
- Create new buildable worktrees directly on `E:` (`git worktree add -b <branch> E:\worktrees\fridayrune\<name> main`) and remove them with `git worktree remove` once merged.

## Commands

With the MinGW `PATH` prepended:

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
cargo build --release --bin friday
```

## Repo conventions

- Leave the stray Japanese-named `.txt` file in the repo root untouched (it is git-ignored).
- `.refs/`, `target/`, and `tmp/` are git-ignored; do not commit them.
- Record notable architectural decisions in `migration/DECISIONS.md` and progress in `migration/PROGRESS.md`.
- `rust-anything` (`rust-anything.cmd`, MCP server) is only for porting non-Rust code (scripts, tools, reference code), not refactoring existing Rust. Never edit recorded cases (`cases.jsonl`, `recorded-from.json`) or loosen tolerances; re-run `record` instead. Note that `rust-anything.cmd selftest` has a known Windows CRLF diff on Python cases.
