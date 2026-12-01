//! Frame-clock driven damped spring for the Compact (64px) ↔ Expanded (475px) palette transition
//! (Friday `PaletteExpansion.cs`: period 0.4 s, damping ratio 0.8 — ADR-0190).
//!
//! The spring is stepped from `FridayUiState::step_animations` (the app's `poll` hook) rather than
//! Rune's declarative layout spring, because commits caused by typing are `Tx::instant` and would
//! otherwise land the height change at once.

/// Underdamped harmonic spring with an exact (analytic) step, so any `dt` lands on the true curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DampedSpring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    /// Undamped period in seconds.
    pub period: f32,
    /// Damping ratio ζ (`< 1.0` overshoots slightly).
    pub damping: f32,
}

/// Distance (points) and speed (points/s) under which the spring snaps to rest.
const REST_DISTANCE: f32 = 0.4;
const REST_SPEED: f32 = 4.0;

/// Expanding (64px → 475px): Friday `PaletteExpansion.cs` / `friday_core::navigation::expansion_spring_f64`
/// (period 0.4 s, ζ 0.8): a ~1.5 % overshoot (~6px) and one smooth rebound back to 475px.
pub const EXPAND_PERIOD: f32 = 0.4;
pub const EXPAND_DAMPING: f32 = 0.8;

/// Collapsing (475px → 64px): the same Friday spring, so a reversal mid-flight keeps one curve;
/// its ~6px cushion stays inside the 64px search header.
pub const COLLAPSE_PERIOD: f32 = 0.4;
pub const COLLAPSE_DAMPING: f32 = 0.8;

impl DampedSpring {
    /// Constructs a spring at rest on `value` with explicit `period` (s) and damping ratio `ζ`.
    pub fn new(value: f32, period: f32, damping: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            period,
            damping,
        }
    }

    /// A spring at rest on `value` configured for Friday's tactile palette expansion feel.
    pub fn palette_expansion(value: f32) -> Self {
        Self::new(value, EXPAND_PERIOD, EXPAND_DAMPING)
    }

    /// Moves the rest point; the current value and velocity carry over, so a reversal mid-flight
    /// (type a character, then Backspace) stays continuous.
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Retargets the palette spring using asymmetric expand/collapse tuning while preserving
    /// current position and velocity across mid-flight reversals.
    pub fn retarget_palette(&mut self, target: f32) {
        if target > self.value {
            self.period = EXPAND_PERIOD;
            self.damping = EXPAND_DAMPING;
        } else if target < self.value {
            self.period = COLLAPSE_PERIOD;
            self.damping = COLLAPSE_DAMPING;
        }
        self.target = target;
    }

    /// Lands on `value` at rest.
    pub fn snap_to(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn is_settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    /// Advances by `dt` seconds. Returns `true` while the spring is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.is_settled() {
            return false;
        }
        if dt > 0.0 {
            let omega = std::f32::consts::TAU / self.period.max(1e-3);
            let zeta = self.damping.clamp(0.0, 0.999);
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let e0 = self.value - self.target;
            let v0 = self.velocity;
            let a = e0;
            let b = (v0 + zeta * omega * e0) / omega_d;
            let decay = (-zeta * omega * dt).exp();
            let (sin, cos) = (omega_d * dt).sin_cos();
            let e = decay * (a * cos + b * sin);
            let v = decay
                * ((b * omega_d - zeta * omega * a) * cos - (a * omega_d + zeta * omega * b) * sin);
            self.value = self.target + e;
            self.velocity = v;
        }
        if (self.value - self.target).abs() < REST_DISTANCE && self.velocity.abs() < REST_SPEED {
            self.snap_to(self.target);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_spring_uses_core_parameters() {
        let s = DampedSpring::palette_expansion(64.0);
        assert_eq!((s.period, s.damping), (0.4, 0.8));
        let mut s = DampedSpring::palette_expansion(0.0);
        s.retarget_palette(1.0);
        s.step(0.1);
        let want = friday_core::navigation::expansion_spring_f64(0.1) as f32;
        assert!((s.value - want).abs() < 1e-4, "{} vs {want}", s.value);
    }

    #[test]
    fn matches_core_expansion_curve() {
        let mut s = DampedSpring::new(0.0, 0.4, 0.8);
        s.set_target(1.0);
        s.step(0.08);
        let want = friday_core::navigation::expansion_spring(0.08);
        assert!((s.value - want).abs() < 1e-3, "{} vs {want}", s.value);
    }

    #[test]
    fn step_size_does_not_change_the_curve() {
        let mut coarse = DampedSpring::palette_expansion(64.0);
        let mut fine = coarse;
        coarse.retarget_palette(475.0);
        fine.retarget_palette(475.0);
        coarse.step(0.12);
        for _ in 0..12 {
            fine.step(0.01);
        }
        assert!((coarse.value - fine.value).abs() < 0.05);
    }

    #[test]
    fn expanding_overshoots_within_headroom_then_settles() {
        let mut s = DampedSpring::palette_expansion(64.0);
        s.retarget_palette(475.0);
        let mut max_h = 0.0_f32;
        let mut steps = 0;
        while s.step(1.0 / 120.0) {
            max_h = max_h.max(s.value);
            steps += 1;
            assert!(steps < 600, "spring never settled");
        }
        assert!(
            max_h > 479.0 && max_h < 475.0 + 24.0,
            "expected organic overshoot inside 24px headroom, got {max_h}"
        );
        assert_eq!(s.value, 475.0);
        assert!(s.is_settled());
    }

    #[test]
    fn overshoots_then_settles_exactly() {
        let mut s = DampedSpring::palette_expansion(475.0);
        s.retarget_palette(64.0);
        let mut min = f32::MAX;
        let mut steps = 0;
        while s.step(1.0 / 120.0) {
            min = min.min(s.value);
            steps += 1;
            assert!(steps < 600, "spring never settled");
        }
        assert!(
            min < 63.0 && min > 56.0,
            "expected a crisp micro-cushion undershoot below 64, got {min}"
        );
        assert_eq!(s.value, 64.0);
        assert!(s.is_settled());
    }
}
