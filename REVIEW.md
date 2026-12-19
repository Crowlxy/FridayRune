# Review instructions

Failure in this repo means crashing or freezing the resident Windows launcher, leaking GPU/VRAM or leaving background windows/hooks stuck, breaking global hotkeys/IME input or Windows 11 Acrylic / Liquid Glass rendering, corrupting user settings/data, or breaking the `target/` junction on `E:`. Those are always Important.

- A claim about behavior needs a file and a line as evidence.
- If a bug is part of a pattern, say so, so every case gets fixed.
- When `crates/friday-backend/` Win32 FFI or `unsafe` code changes, check handle lifetimes, UTF-16 null termination, error paths, and `// SAFETY:` invariants.
- When `crates/friday-app/` window lifecycle changes (`main.rs`, `notes_window`, `window_switcher`, `idle_close`), check `release_gpu_when_closed`, focus/activation restoration, and zero-VRAM standby behavior.
- When `crates/friday-ui-glass/` changes, check DX12/WGSL resource lifetimes and fallback behavior when desktop capture or GPU resources are unavailable.
- When `crates/friday-search/` changes, check indexing latency, timestamp/cancellation guards, and exclusion of destructive system actions from learning.
- Skip `Cargo.lock`, `assets/`, `migration/`, and anything `cargo clippy` or `cargo test` already checks.
- Style and naming are a Nit. Report five of those at most.
