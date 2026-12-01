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

/// Damped harmonic spring matching Friday's `PaletteExpansion.cs` (period 0.4s, damping ratio 0.8)
/// in `f64` precision (verified 25/25 against `paletteexpansion-rs`).
pub fn expansion_spring_f64(elapsed_sec: f64) -> f64 {
    if elapsed_sec <= 0.0 {
        return 0.0;
    }
    const PERIOD: f64 = 0.4;
    const ZETA: f64 = 0.8;
    let omega = std::f64::consts::TAU / PERIOD;
    let decay = (-ZETA * omega * elapsed_sec).exp();
    if decay < 0.0005 {
        return 1.0;
    }
    let root = (1.0 - ZETA * ZETA).sqrt();
    let omega_d = omega * root;
    let cos_term = (omega_d * elapsed_sec).cos();
    let sin_term = (ZETA / root) * (omega_d * elapsed_sec).sin();
    1.0 - decay * (cos_term + sin_term)
}

/// `f32` wrapper around [`expansion_spring_f64`].
pub fn expansion_spring(elapsed_sec: f32) -> f32 {
    expansion_spring_f64(f64::from(elapsed_sec)) as f32
}

/// East Asian wide character test matching `Friday.Core.Palette.ArgumentFields.IsWide`
/// (verified 943/943 against `argumentfields-rs`).
fn is_wide_arg_char(c: u32) -> bool {
    matches!(
        c,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD
    )
}

/// Display width units of an argument title (full-width East Asian = 2, narrow/Latin = 1),
/// matching `ArgumentFields.TitleUnits` (verified 943/943).
pub fn argument_title_units(title: &str) -> usize {
    title
        .chars()
        .map(|ch| {
            if is_wide_arg_char(u32::from(ch)) {
                2
            } else {
                1
            }
        })
        .sum()
}

/// Inline argument field width in DIP matching `ArgumentFields.FieldWidth` (ADR-0018):
/// `clamp(title_units(title) * 7.0 + 34.0, 72.0, 160.0)`.
pub fn argument_field_width(title: &str) -> f32 {
    (argument_title_units(title) as f32 * 7.0 + 34.0).clamp(72.0, 160.0)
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
        // Match paletteexpansion-rs f64 gate at t = 0.1
        assert!((expansion_spring_f64(0.1) - 0.5257054313).abs() < 1e-8);
    }

    #[test]
    fn argument_field_width_matches_east_asian_units() {
        assert_eq!(argument_title_units("ünïcödé"), 7);
        assert_eq!(argument_field_width("ünïcödé"), 83.0);
        assert_eq!(argument_title_units("宛先"), 4);
        assert_eq!(argument_field_width("宛先"), 72.0);
    }
}
