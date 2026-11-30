//! Palette navigation stack, Esc ladder (`PaletteEscape` parity), and damped spring expansion
//! (`PaletteExpansion` parity: period 0.4s, damping ratio 0.8).

use crate::models::PaletteMode;
use crate::settings::WindowMode;

/// Action decided by pressing Escape inside the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscapeOutcome {
    CloseDialog,
    ClosePopover,
    ExitQuickLook,
    LeaveArguments,
    ClearQuery,
    LeaveFolder,
    PopMode,
    HidePalette,
    NoOp,
}

/// Snapshot of palette state needed to compute the Esc / Backspace ladder deterministically.
#[derive(Clone, Debug, Default)]
pub struct EscapeContext {
    pub dialog_open: bool,
    pub popover_open: bool,
    pub quick_look_open: bool,
    pub in_arguments: bool,
    pub query_non_empty: bool,
    pub in_folder_drilldown: bool,
    pub mode: PaletteMode,
    pub is_ime_composing: bool,
}

/// Evaluates Friday's exact Esc ladder (preserving IME composition priority).
pub fn evaluate_escape(ctx: &EscapeContext) -> EscapeOutcome {
    if ctx.is_ime_composing {
        return EscapeOutcome::NoOp;
    }
    if ctx.dialog_open {
        return EscapeOutcome::CloseDialog;
    }
    if ctx.popover_open {
        return EscapeOutcome::ClosePopover;
    }
    if ctx.quick_look_open {
        return EscapeOutcome::ExitQuickLook;
    }
    if ctx.in_arguments {
        return EscapeOutcome::LeaveArguments;
    }
    if ctx.query_non_empty {
        return EscapeOutcome::ClearQuery;
    }
    if ctx.in_folder_drilldown {
        return EscapeOutcome::LeaveFolder;
    }
    if ctx.mode != PaletteMode::Launcher {
        return EscapeOutcome::PopMode;
    }
    EscapeOutcome::HidePalette
}

/// Evaluates Backspace when the search field was empty before the keypress:
/// climbs the same ladder as Escape, EXCEPT it never hides the palette.
pub fn evaluate_empty_backspace(ctx: &EscapeContext) -> EscapeOutcome {
    if ctx.is_ime_composing || ctx.dialog_open || ctx.popover_open || ctx.quick_look_open {
        return EscapeOutcome::NoOp;
    }
    if ctx.in_arguments {
        return EscapeOutcome::LeaveArguments;
    }
    if ctx.in_folder_drilldown {
        return EscapeOutcome::LeaveFolder;
    }
    if ctx.mode != PaletteMode::Launcher {
        return EscapeOutcome::PopMode;
    }
    EscapeOutcome::NoOp
}

/// Whether the palette should currently be rendered in the 64px compact bar shape (ADR-0105).
pub fn is_compact_collapsed(
    window_mode: WindowMode,
    mode: PaletteMode,
    query_empty: bool,
    is_composing: bool,
    manually_expanded: bool,
) -> bool {
    window_mode == WindowMode::Compact
        && mode == PaletteMode::Launcher
        && query_empty
        && !is_composing
        && !manually_expanded
}

/// Damped harmonic spring matching Friday's `PaletteExpansion.cs` (period 0.4s, damping ratio 0.8).
/// Returns progress in `0.0..` (briefly overshoots slightly above 1.0 before settling at 1.0).
pub fn expansion_spring(elapsed_sec: f32) -> f32 {
    if elapsed_sec <= 0.0 {
        return 0.0;
    }
    const PERIOD: f32 = 0.4;
    const ZETA: f32 = 0.8;
    let omega = std::f32::consts::TAU / PERIOD;
    let decay = (-ZETA * omega * elapsed_sec).exp();
    if decay < 0.0005 {
        return 1.0;
    }
    let omega_d = omega * (1.0 - ZETA * ZETA).sqrt();
    let cos_term = (omega_d * elapsed_sec).cos();
    let sin_term = (ZETA / (1.0 - ZETA * ZETA).sqrt()) * (omega_d * elapsed_sec).sin();
    1.0 - decay * (cos_term + sin_term)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_ladder_follows_exact_friday_precedence() {
        let mut ctx = EscapeContext {
            dialog_open: true,
            popover_open: true,
            quick_look_open: true,
            in_arguments: true,
            query_non_empty: true,
            in_folder_drilldown: true,
            mode: PaletteMode::FileSearch,
            is_ime_composing: true,
        };
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::NoOp);
        ctx.is_ime_composing = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::CloseDialog);
        ctx.dialog_open = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::ClosePopover);
        ctx.popover_open = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::ExitQuickLook);
        ctx.quick_look_open = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::LeaveArguments);
        ctx.in_arguments = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::ClearQuery);
        ctx.query_non_empty = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::LeaveFolder);
        ctx.in_folder_drilldown = false;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::PopMode);
        ctx.mode = PaletteMode::Launcher;
        assert_eq!(evaluate_escape(&ctx), EscapeOutcome::HidePalette);
    }

    #[test]
    fn empty_backspace_never_hides_palette() {
        let ctx = EscapeContext {
            mode: PaletteMode::Launcher,
            ..Default::default()
        };
        assert_eq!(evaluate_empty_backspace(&ctx), EscapeOutcome::NoOp);
    }

    #[test]
    fn compact_mode_stays_collapsed_during_ime_or_empty_root() {
        assert!(is_compact_collapsed(
            WindowMode::Compact,
            PaletteMode::Launcher,
            true,
            false,
            false
        ));
        assert!(!is_compact_collapsed(
            WindowMode::Compact,
            PaletteMode::Launcher,
            false,
            false,
            false
        ));
        assert!(!is_compact_collapsed(
            WindowMode::Compact,
            PaletteMode::Launcher,
            true,
            false,
            true
        ));
        assert!(!is_compact_collapsed(
            WindowMode::Expanded,
            PaletteMode::Launcher,
            true,
            false,
            false
        ));
    }

    #[test]
    fn expansion_spring_overshoots_slightly_and_settles() {
        assert_eq!(expansion_spring(0.0), 0.0);
        let peak = expansion_spring(0.25);
        assert!(peak > 0.95 && peak < 1.05, "unexpected spring value {peak}");
        assert_eq!(expansion_spring(2.0), 1.0);
    }
}
