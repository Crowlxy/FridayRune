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
const REST_DISTANCE: f32 = 0.5;
const REST_SPEED: f32 = 5.0;

impl DampedSpring {
    /// A spring at rest on `value` with Friday's palette expansion feel (0.4 s, ζ 0.8).
    pub fn palette_expansion(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            period: 0.4,
            damping: 0.8,
        }
    }

    /// Moves the rest point; the current value and velocity carry over, so a reversal mid-flight
    /// (type a character, then Backspace) stays continuous.
    pub fn set_target(&mut self, target: f32) {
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
    fn matches_core_expansion_curve() {
        let mut s = DampedSpring::palette_expansion(0.0);
        s.set_target(1.0);
        s.step(0.08);
        let want = friday_core::navigation::expansion_spring(0.08);
        assert!((s.value - want).abs() < 1e-3, "{} vs {want}", s.value);
    }

    #[test]
    fn step_size_does_not_change_the_curve() {
        let mut coarse = DampedSpring::palette_expansion(64.0);
        let mut fine = coarse;
        coarse.set_target(475.0);
        fine.set_target(475.0);
        coarse.step(0.12);
        for _ in 0..12 {
            fine.step(0.01);
        }
        assert!((coarse.value - fine.value).abs() < 0.05);
    }

    #[test]
    fn overshoots_then_settles_exactly() {
        let mut s = DampedSpring::palette_expansion(475.0);
        s.set_target(64.0);
        let mut min = f32::MAX;
        let mut steps = 0;
        while s.step(1.0 / 120.0) {
            min = min.min(s.value);
            steps += 1;
            assert!(steps < 600, "spring never settled");
        }
        assert!(
            min < 60.0,
            "expected a small undershoot below 64, got {min}"
        );
        assert_eq!(s.value, 64.0);
        assert!(s.is_settled());
    }
}
