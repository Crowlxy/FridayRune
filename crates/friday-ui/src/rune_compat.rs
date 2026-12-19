//! Compatibility boundary isolating `friday-ui` (and `friday-app`) from upstream Rune API churn.
//!
//! When Rune changes or removes a convenience helper, keep the adaptation in this module so call
//! sites across the workspace stay small and stable.

/// Ensures Rune's element/host hooks are registered before constructing a standalone
/// `rune::Runtime` outside `rune::App` (such as headless tests) or before `rune::run` on
/// `x86_64-pc-windows-gnu`.
///
/// On `x86_64-pc-windows-gnu`, upstream Rune's `.init_array` pre-main constructor may not run
/// automatically, leaving host hooks unregistered unless `rune::ensure_el_hooks()` is invoked.
/// This call is idempotent (`Once`-guarded) and safe to keep across Rune upgrades.
pub fn ensure_runtime_hooks() {
    rune::ensure_el_hooks();
}
