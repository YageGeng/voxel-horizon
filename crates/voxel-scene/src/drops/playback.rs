//! Render-time playback of replicated ground stacks. Physics and pickup always
//! use the most recent authoritative DroppedItem, never this delayed center.

use std::collections::VecDeque;

use bevy::prelude::*;
use voxel_world::DroppedItem;

/// One authoritative center on the local playback clock.
#[derive(Clone, Copy)]
struct Sample {
    at: f64,
    position: Vec3,
    velocity: Vec3,
}

/// A short per-entity history, independent of reliable changes to the stack count.
#[derive(Component)]
pub struct DropPlayback {
    started_at: f64,
    latest: Sample,
    history: VecDeque<Sample>,
}

impl DropPlayback {
    // Two server frames absorb an isolated missing packet before extrapolation.
    const DELAY: f64 = 2. / voxel_core::DayTime::TPS as f64;
    const MAX_GAP: f64 = 0.25;
    /// Snap a discontinuous relocation rather than sliding through intervening blocks.
    const MAX_STEP: f32 = 4.;

    /// Starts at the spawn center. Stationary replicas need no history allocation.
    pub fn new(now: f64, drop: &DroppedItem) -> Self {
        Self {
            started_at: now,
            latest: Sample {
                at: now,
                position: drop.position(),
                velocity: drop.velocity(),
            },
            history: VecDeque::new(),
        }
    }

    /// Places packets on the server's simulation timeline so arrival jitter does
    /// not change flight speed. The spawn is the first timestamped sample.
    pub fn push(&mut self, now: f64, interval: f64, drop: &DroppedItem) {
        let position = drop.position();
        let velocity = drop.velocity();
        let age = now - self.latest.at;
        if age > Self::MAX_GAP
            || self.latest.position.distance_squared(position)
                > Self::MAX_STEP * Self::MAX_STEP
        {
            // A correction or a resumed stream must not sweep through intervening cells.
            *self = Self::new(now, drop);
            return;
        }
        // Bound clock drift without stretching each segment to its packet arrival time.
        let at = (self.latest.at + interval)
            .clamp(now - Self::DELAY, now + Self::DELAY);
        if at > self.latest.at {
            // Four samples cover the delay and a short burst of queued datagrams.
            if self.history.len() == 4 {
                self.history.pop_front();
            }
            self.history.push_back(self.latest);
        }
        self.latest = Sample {
            at,
            position,
            velocity,
        };
    }

    /// Interpolates along the sampled path. A single late packet may use the
    /// last velocity briefly, but a lost stream must not send the item flying away.
    pub(super) fn sample(&self, now: f64) -> (Vec3, bool) {
        // Start moving immediately at launch velocity while the first interval fills.
        // Accumulate half of each frame as playback delay until the buffer is primed.
        let delay = ((now - self.started_at) * 0.5).clamp(0., Self::DELAY);
        let time = now - delay;
        let mut end = self.latest;
        if time >= end.at {
            let lead = (time - end.at).min(0.05) as f32;
            // Cap the extra travel of fast falls if a landing packet arrives late.
            let offset =
                (end.velocity * lead).clamp_length_max(DroppedItem::SIZE);
            return (end.position + offset, end.velocity == Vec3::ZERO);
        }
        for &start in self.history.iter().rev() {
            if time >= start.at {
                let t = ((time - start.at) / (end.at - start.at)) as f32;
                return (start.position.lerp(end.position, t), false);
            }
            end = start;
        }
        (end.position, end.velocity == Vec3::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_inventory::{Item, ItemStack};

    /// A first pose captured 3 ticks after spawn but delivered 6 ticks later cannot
    /// rewind a constantly advancing drop that is already moving on screen.
    #[test]
    fn late_first_pose_preserves_forward_motion() {
        let stack = ItemStack::new(Item::new(1, 64), 1);
        let flight = |x| {
            DroppedItem::mirrored(stack, Vec3::X * x, Vec3::X * 4.).unwrap()
        };
        let mut playback = DropPlayback::new(0., &flight(0.));
        let before = playback.sample(11. / 128.).0.x;
        playback.push(12. / 128., 3. / 64., &flight(0.1875));
        let after = playback.sample(12. / 128.).0.x;
        assert!(after > before);
        assert_eq!(after, 0.1875);
    }

    /// A burst of delayed packets must still play in simulation order, ending on the floor.
    #[test]
    fn batched_packets_preserve_the_landing_segment() {
        let stack = ItemStack::new(Item::new(1, 64), 1);
        let falling = |y| {
            DroppedItem::mirrored(stack, Vec3::Y * y, Vec3::NEG_Y * 4.).unwrap()
        };
        let mut playback = DropPlayback::new(0., &falling(2.));
        playback.push(0.0625, 0.0625, &falling(1.75));
        // The next two datagrams arrive on the same render frame.
        playback.push(0.15625, 0.0625, &falling(1.5));
        let landed =
            DroppedItem::mirrored(stack, Vec3::Y * 1.25, Vec3::ZERO).unwrap();
        playback.push(0.15625, 0.0625, &landed);
        assert_eq!(
            playback.sample(0.09375 + DropPlayback::DELAY),
            (Vec3::Y * 1.625, false)
        );
        assert_eq!(
            playback.sample(0.15625 + DropPlayback::DELAY),
            (Vec3::Y * 1.375, false)
        );
        assert_eq!(
            playback.sample(0.1875 + DropPlayback::DELAY),
            (landed.position(), true)
        );
        assert_eq!(playback.sample(5.), (landed.position(), true));
    }

    /// Lost snapshots can only carry an item a short distance. Large corrections
    /// start a fresh path instead of animating through unrelated terrain.
    #[test]
    fn missing_stream_and_discontinuous_corrections_are_bounded() {
        let stack = ItemStack::new(Item::new(1, 64), 1);
        let fall =
            DroppedItem::mirrored(stack, Vec3::Y * 32., Vec3::NEG_Y * 32.)
                .unwrap();
        let mut playback = DropPlayback::new(0., &fall);
        let (stopped, _) = playback.sample(1.);
        assert!(
            (fall.position().distance(stopped) - DroppedItem::SIZE).abs()
                < 1e-5
        );
        assert_eq!(playback.sample(2.).0, stopped);
        let rest = DroppedItem::mirrored(stack, Vec3::Y, Vec3::ZERO).unwrap();
        playback.push(2., 2., &rest);
        assert_eq!(playback.sample(2.), (Vec3::Y, true));
        playback.push(2.05, 0.05, &fall);
        assert_eq!(playback.sample(2.05), (fall.position(), false));
    }
}
