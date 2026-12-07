//! Presentation clocks for distance-driven walking and a single local player's hand swing.

use bevy::prelude::*;
use std::time::Duration;

/// Shared visual swing, independent of block hardness and both camera representations.
#[derive(Default, Resource)]
pub struct HandSwing(Option<Duration>);

impl HandSwing {
    const PERIOD: Duration = Duration::from_millis(300);

    /// Returns the current swing fraction, or no pose once the hand has settled.
    #[must_use]
    pub fn phase(&self, now: Duration) -> Option<f32> {
        let start = self.0?;
        // A future start reserves one follow-up stroke. Its predecessor still renders to completion.
        let elapsed = if now < start {
            Self::PERIOD.checked_sub(start.saturating_sub(now))?
        } else {
            now.saturating_sub(start)
        };
        (elapsed < Self::PERIOD)
            .then(|| elapsed.as_secs_f32() / Self::PERIOD.as_secs_f32())
    }

    /// A new tap may buffer one follow-up. Holding only repeats a stroke once it finishes.
    pub(crate) fn strike(&mut self, now: Duration, pressed: bool) {
        match self.0 {
            Some(start) if start > now => {}
            Some(start) if now.saturating_sub(start) < Self::PERIOD => {
                if pressed {
                    self.0 = Some(start.saturating_add(Self::PERIOD));
                }
            }
            _ => self.0 = Some(now),
        }
    }

    /// Cancels presentation state when gameplay loses input ownership.
    pub(crate) fn cancel(&mut self) {
        self.0 = None;
    }
}

/// The last rendered feet exclude blocked motion and account for multiple fixed ticks per frame.
#[derive(Default)]
pub(super) struct Gait {
    last: Option<Vec3>,
    phase: f32,
    weight: f32,
}

impl Gait {
    /// Advances by distance only when supported and blends the stride away at rest. Returns
    /// the leg swing (the sine of the cycle) and its rate (the cosine), both scaled by the blend.
    pub(super) fn advance(
        &mut self,
        feet: Vec3,
        grounded: bool,
        dt: f32,
    ) -> Vec2 {
        let distance = self
            .last
            .replace(feet)
            .map_or(0., |last| feet.xz().distance(last.xz()));
        // Drop discontinuities from spawn and benchmark teleports.
        let step = if grounded && distance <= 2. && dt > 0. {
            distance
        } else {
            0.
        };
        self.phase = (self.phase + step * 3.6) % std::f32::consts::TAU;
        let target = if dt > 0. {
            (step / dt / 5.).min(1.)
        } else {
            0.
        };
        self.weight += (target - self.weight) * (1. - (-14. * dt).exp());
        // Finish the blend once the remaining limb displacement is imperceptible.
        if step == 0. && self.weight < 1e-5 {
            self.weight = 0.;
        }
        Vec2::from(self.phase.sin_cos()) * self.weight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocked input contributes no stride and airborne displacements never advance the cycle.
    #[test]
    fn gait_uses_ground_distance_only() {
        let mut gait = Gait::default();
        gait.advance(Vec3::ZERO, true, 0.1);
        assert!(gait.advance(Vec3::X * 0.4, true, 0.1).x > 0.1);
        let phase = gait.phase;
        gait.advance(Vec3::ONE, false, 0.1);
        assert_eq!(gait.phase, phase);
        for _ in 0..10 {
            gait.advance(Vec3::ONE, true, 0.1);
        }
        assert_eq!(gait.weight, 0., "resting legs must stop changing");
        assert_eq!(gait.phase, phase);
    }
}
