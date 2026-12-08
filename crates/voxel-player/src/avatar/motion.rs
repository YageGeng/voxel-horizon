//! Presentation clocks of the local player's hand: the mining swing and short gestures.

use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;

use super::Hand;

/// The hand's visual swing, independent of block hardness; every view sees the same one.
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

/// A short hand gesture that is not a swing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gesture {
    /// A block was placed.
    Place,
    /// A block was used: a menu opened or a door, trapdoor or gate toggled.
    Interact,
}

/// The latest gesture, the hand making it and when it started; a new gesture restarts the
/// clock.
#[derive(Default, Resource)]
pub struct HandGesture(Option<(Gesture, Hand, Duration)>);

impl HandGesture {
    /// How long a gesture plays.
    pub const PERIOD: Duration = Duration::from_millis(250);

    /// Starts `kind` by `hand` at `now`.
    pub(crate) fn gesture(&mut self, kind: Gesture, hand: Hand, now: Duration) {
        self.0 = Some((kind, hand, now));
    }

    /// The gesture under way at `now` and its fraction, or `None` once it has finished.
    #[must_use]
    pub fn phase(&self, now: Duration) -> Option<(Gesture, f32)> {
        self.phase_with_hand(now)
            .map(|(kind, _, phase)| (kind, phase))
    }

    /// The gesture under way at `now`, its hand and its fraction, or `None` once finished.
    #[must_use]
    pub fn phase_with_hand(
        &self,
        now: Duration,
    ) -> Option<(Gesture, Hand, f32)> {
        let (kind, hand, start) = self.0?;
        let elapsed = now.checked_sub(start)?;
        (elapsed < Self::PERIOD)
            .then(|| (kind, hand, elapsed.div_duration_f32(Self::PERIOD)))
    }
}

/// Starts gestures at the current virtual time from gameplay systems.
#[derive(SystemParam)]
pub(crate) struct Gestures<'w> {
    clock: ResMut<'w, HandGesture>,
    time: Res<'w, Time<Virtual>>,
}

impl Gestures<'_> {
    /// Starts `kind` by `hand` now.
    pub(crate) fn play(&mut self, kind: Gesture, hand: Hand) {
        self.clock.gesture(kind, hand, self.time.elapsed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gesture reports its kind and phase until its period has passed.
    #[test]
    fn gesture_phase_expires() {
        let mut clock = HandGesture::default();
        let start = Duration::from_secs(3);
        clock.gesture(Gesture::Place, Hand::Off, start);
        assert_eq!(clock.phase(start), Some((Gesture::Place, 0.)));
        let half = start + HandGesture::PERIOD / 2;
        assert_eq!(
            clock.phase_with_hand(half),
            Some((Gesture::Place, Hand::Off, 0.5))
        );
        assert_eq!(clock.phase(start + HandGesture::PERIOD), None);
        clock.gesture(Gesture::Interact, Hand::Main, start);
        assert_eq!(clock.phase(start).map(|g| g.0), Some(Gesture::Interact));
    }
}
