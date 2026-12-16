//! Delayed snapshot playback for remote avatars.

use std::{
    collections::VecDeque,
    f32::consts::{PI, TAU},
};

use bevy::prelude::*;
use voxel_player::{InWater, Look, OnGround, PhysicsPos, Velocity};
use voxel_protocol::PlayerSnapshot;

/// A short ordered timeline retained by each replicated avatar.
#[derive(Component, Default)]
pub struct RemoteInterpolator(VecDeque<(f64, PlayerSnapshot)>);

impl RemoteInterpolator {
    /// Maximum number of samples retained for delayed playback.
    const HISTORY_LIMIT: usize = 32;
    /// Playback delay in seconds to absorb irregular network delivery.
    const PLAYBACK_DELAY: f64 = 0.10;

    /// Movement effects must not interpret interpolation across a packet gap
    /// or a horizontal teleport as a sequence of short, plausible footsteps.
    pub(crate) fn continuous(&self) -> bool {
        let Some((start, a)) = self.0.front() else {
            return false;
        };
        self.0.get(1).is_none_or(|(end, b)| {
            let dt = (end - start) as f32;
            let travel = Vec3::from(a.position)
                .xz()
                .distance_squared(Vec3::from(b.position).xz());
            dt <= 0.25 && travel <= (6. * dt + 0.25).powi(2)
        })
    }

    /// Feed the shared client timeline, retaining distinct times during stalled frames.
    /// A recorded session can use the same timeline without an active connection.
    pub fn push(&mut self, time: f64, snapshot: PlayerSnapshot) {
        if self.0.back().is_some_and(|(last, _)| *last >= time) {
            self.0.pop_back();
        }
        if self.0.len() == Self::HISTORY_LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((time, snapshot));
    }

    /// Samples both endpoints at the delayed playback time, clamping outside available history.
    fn sample(&mut self, time: f64) -> Option<(Vec3, Vec3, Look, bool, bool)> {
        while self.0.get(1).is_some_and(|(next, _)| *next <= time) {
            self.0.pop_front();
        }
        let (start, a) = self.0.front()?;
        let (end, b) = self
            .0
            .get(1)
            .map_or((start, a), |(time, pose)| (time, pose));
        let t = if end > start {
            ((time - start) / (end - start)).clamp(0., 1.) as f32
        } else {
            0.
        };
        let yaw_arc = (b.yaw - a.yaw + PI).rem_euclid(TAU) - PI;
        Some((
            // Preserve an unchanged cell coordinate for remote hand lighting and tint.
            Vec3::from(a.position).lerp_monotonic(b.position.into(), t),
            Vec3::from(a.velocity).lerp(b.velocity.into(), t),
            Look {
                yaw: a.yaw + t * yaw_arc,
                pitch: a.pitch + (b.pitch - a.pitch) * t,
            },
            a.on_ground,
            a.in_water,
        ))
    }

    /// Publish one coherent pose for animation, rendering and contact audio each frame.
    /// Schedule this directly when playing back snapshots outside the network plugin.
    pub fn update(
        time: Res<'_, Time<Real>>,
        mut players: Query<
            '_,
            '_,
            (
                &mut Self,
                &mut Transform,
                &mut PhysicsPos,
                &mut Look,
                &mut Velocity,
                &mut OnGround,
                &mut InWater,
            ),
        >,
    ) {
        for (
            mut history,
            mut transform,
            mut physics,
            mut look,
            mut velocity,
            mut ground,
            mut water,
        ) in &mut players
        {
            if let Some((position, v, facing, grounded, wet)) =
                history.sample(time.elapsed_secs_f64() - Self::PLAYBACK_DELAY)
            {
                transform.translation = position;
                *physics = PhysicsPos {
                    prev: position,
                    curr: position,
                };
                *look = facing;
                velocity.0 = v;
                ground.0 = grounded;
                water.set_if_neq(InWater(wet));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repeated snapshots at the same cell must not move a remote holder into
    /// the floor or switch its biome for a single fractional tick.
    #[test]
    fn stationary_remote_hands_keep_their_light_and_biome_cell() {
        let mut history = RemoteInterpolator::default();
        let feet = Vec3::new(578., 578., -32.);
        for time in [0., 1.] {
            history.push(
                time,
                PlayerSnapshot::builder()
                    .player_id(voxel_protocol::PlayerId::local())
                    .position(feet.to_array())
                    .velocity([0.; 3])
                    .yaw(0.)
                    .pitch(0.)
                    .build(),
            );
        }
        assert_eq!(history.sample(0.0105).unwrap().0.floor(), feet);
    }

    /// A delayed halfway sample blends kinematics while yaw crosses the seam by the short arc.
    #[test]
    fn blend_and_clamp_across_yaw_seam() {
        let mut history = RemoteInterpolator::default();
        let snapshot = |x, yaw| {
            PlayerSnapshot::builder()
                .player_id(voxel_protocol::PlayerId::local())
                .position([x, 0., 0.])
                .velocity([x, 0., 0.])
                .yaw(yaw)
                .pitch(x / 10.)
                .build()
        };
        history.push(1., snapshot(0., PI - 0.1));
        history.push(2., snapshot(2., -PI + 0.1));
        assert_eq!(history.sample(0.).expect("first").0, Vec3::ZERO);
        let (position, velocity, look, _, _) =
            history.sample(1.5).expect("midpoint");
        assert_eq!(position, Vec3::X);
        assert_eq!(velocity, Vec3::X);
        assert!(
            (look.yaw - PI).abs() < 1e-5 && (look.pitch - 0.1).abs() < 1e-5
        );
        assert_eq!(history.sample(3.).expect("last").0, Vec3::X * 2.);
    }
}
