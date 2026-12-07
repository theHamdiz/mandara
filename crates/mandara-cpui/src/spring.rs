//! A small analytic spring for CPUI surfaces.
//!
//! `mandara-core`'s general spring is deliberately not imported here because
//! that crate currently owns GPUI types. This scalar, critically damped form
//! gives the Phase 0 surface one frame-driven motion primitive without adding
//! that renderer dependency back.

/// Angular frequency for the bar's compact feedback spring.
const PULSE_OMEGA_RAD_PER_S: f32 = 20.0;
/// Movement below this many logical pixels is not visible in the bar.
const REST_DISTANCE_PX: f32 = 0.01;
/// Matching velocity threshold, in logical pixels per second.
const REST_VELOCITY_PX_PER_S: f32 = 0.01;
/// A long debugger pause must not make the next animation frame jump.
const MAX_STEP_S: f32 = 0.1;

/// A scalar critically damped spring with an analytic, frame-rate-independent
/// step function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
}

impl Spring {
    /// Starts at rest at `value`.
    pub const fn new(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
        }
    }

    /// Current value in logical pixels.
    pub const fn value(self) -> f32 {
        self.value
    }

    /// Whether another frame is required to reach the target.
    pub fn is_animating(self) -> bool {
        (self.value - self.target).abs() > REST_DISTANCE_PX
            || self.velocity.abs() > REST_VELOCITY_PX_PER_S
    }

    /// Changes the target without discarding the current velocity.
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Advances by `elapsed_s`, returning whether the next animation frame is
    /// needed. The solution is the closed form of a critically damped spring.
    pub fn advance(&mut self, elapsed_s: f32) -> bool {
        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let elapsed_s = elapsed_s.clamp(0.0, MAX_STEP_S);
        let offset = self.value - self.target;
        let coefficient = self.velocity + PULSE_OMEGA_RAD_PER_S * offset;
        let decay = (-PULSE_OMEGA_RAD_PER_S * elapsed_s).exp();
        let next_offset = (offset + coefficient * elapsed_s) * decay;
        self.velocity = (self.velocity - PULSE_OMEGA_RAD_PER_S * coefficient * elapsed_s) * decay;
        self.value = self.target + next_offset;
        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        true
    }
}

impl Default for Spring {
    fn default() -> Self {
        Self::new(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_its_target_without_a_frame_rate_dependency() {
        let mut sixty_hz = Spring::new(0.0);
        let mut one_twenty_hz = Spring::new(0.0);
        sixty_hz.set_target(12.0);
        one_twenty_hz.set_target(12.0);
        for _ in 0..60 {
            sixty_hz.advance(1.0 / 60.0);
        }
        for _ in 0..120 {
            one_twenty_hz.advance(1.0 / 120.0);
        }

        assert!((sixty_hz.value() - one_twenty_hz.value()).abs() < REST_DISTANCE_PX);
        assert!(!sixty_hz.is_animating());
        assert!(!one_twenty_hz.is_animating());
    }
}
