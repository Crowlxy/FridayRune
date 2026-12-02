# AGENTS.md — fridayrune

Guide for coding agents (Antigravity, Claude Code, Codex, etc.) working in this repo.

## Project

- Rust workspace (edition 2024, resolver 3). Crates in `crates/`:
  `friday-core`, `friday-search`, `friday-backend`, `friday-ui-glass`, `friday-ui`, `friday-app`.
- UI framework: Rune, pinned by git rev in the root `Cargo.toml`, patched to `vendor/rune` (excluded from the workspace).
- Migration notes and decisions live in `migration/` (start with `migration/RESUME_HERE.md`).
- `.refs/`, `target/`, `tmp/` are git-ignored. Do not commit them.
- Leave the stray Japanese-named `.txt` file in the repo root alone (see `.gitignore`).

## Environment (Windows)

- Rust toolchain: `stable-x86_64-pc-windows-gnu` (GNU, not MSVC).
- Building crates that need `dlltool` (e.g. `windows-sys`, `pyo3-ffi`) fails with
  `error calling dlltool 'dlltool.exe': program not found` unless MinGW-w64 is on `PATH`.
- MinGW-w64 (WinLibs) is already installed locally at:
  `C:\Users\hru00\.local\winlibs\mingw64\bin`
  It is NOT on the permanent PATH. Prepend it per command:

  ```powershell
  $env:Path = "$env:USERPROFILE\.local\winlibs\mingw64\bin;" + $env:Path
  ```

- Do NOT install another MinGW/WinLibs (winget etc.) and do NOT change the persistent PATH or switch the default toolchain to MSVC without asking the user.
- PowerShell script execution is disabled. Call `npm.cmd`, `rust-anything.cmd` (with the `.cmd` suffix), not the `.ps1` shims.

## target/ lives on E: (junction)

- To save space on C:, `target/` in the main checkout and in every T3 worktree (`C:\Users\hru00\.t3\worktrees\fridayrune\*`) is a junction to `E:\cargo-target\...` (a USB SSD). Paths are unchanged: `target\release\friday.exe` and all cargo commands work as before.
- Never run `cargo clean` and never delete or recreate a `target` folder: if the junction disappears, the next build recreates `target` on C: and fills the disk.
- Do not set `CARGO_TARGET_DIR` (it moves the exe output).
- If a build fails because E: cannot be found, the USB SSD is disconnected: stop and report it; do not delete or recreate `target`.
- New heavy worktrees (anything that builds the workspace) go on E:, not under `C:\Users\hru00\.t3\worktrees`:
  `git worktree add -b <branch> E:\worktrees\fridayrune\<name> main`. Their `target/` is then on E: directly (no junction, no `CARGO_TARGET_DIR`).
  Remove them with `git worktree remove` once merged.

## rust-anything

[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything) v5.1.0 is installed globally via npm
(`npm.cmd install -g rust-anything`). It ports TypeScript/JavaScript, Python, Go, Ruby, Java, etc. to Rust one verified unit at a time.
It is registered as an MCP server (28 tools) for Claude Code, Codex and Antigravity
(`~/.gemini/config/mcp_config.json`, skill in `~/.gemini/config/skills/rust-anything/`).

- This repo is already Rust. Use rust-anything only for non-Rust code that is being ported (scripts, tools, reference code).
  It is not a tool for refactoring existing Rust.
- Loop per unit: `analyze` → `bridge` → `record` → port `src/port.rs` → `build` → `diff` → `shadow` → `gate`.
- Never edit recorded cases (`cases.jsonl`, `recorded-from.json`) or loosen tolerances to make a port pass. Re-run `record` instead.
- Check the setup with `rust-anything.cmd doctor`.
- Known issue: `rust-anything.cmd selftest` does not pass fully on this machine.
  Python cases differ by CRLF (`ok\r\n...`) on Windows. No missed bad ports (0 NOT CAUGHT), and the correct port passes.
  Missing optional compilers (`cc`, `go`, `java`, `ruby`, `php`, `swiftc`) mean those languages cannot be ported here yet.

## Working rules

- Prefer small, verifiable changes. Run `cargo check` / `cargo test` for the affected crates (with the MinGW PATH above) before reporting done.
- Keep `unsafe` blocks documented. The workspace denies `undocumented_unsafe_blocks` and `unsafe_op_in_unsafe_fn`.
- Record notable decisions in `migration/DECISIONS.md` and progress in `migration/PROGRESS.md`.
