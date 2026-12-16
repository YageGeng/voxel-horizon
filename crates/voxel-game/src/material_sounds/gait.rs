//! Footfalls from simulation boundaries and from the separate remote presentation timeline.

use bevy::{ecs::query::QueryData, prelude::*};
use typed_builder::TypedBuilder;
use voxel_physics::{PLAYER_FIXED_DT, PlayerMotion};
use voxel_player::{
    CameraMode, InWater, LocalPlayer, MoveIntent, MovementCue, OnGround,
    PhysicsPos, Velocity,
};

use super::{Cause, Impact, Impacts, Listener, surface::Ground};
use crate::net::RemoteInterpolator;

/// Both paths sample the same body components, never the camera or visual correction offset.
#[derive(QueryData, TypedBuilder)]
pub(super) struct Walker {
    position: &'static PhysicsPos,
    velocity: &'static Velocity,
    grounded: &'static OnGround,
    water: &'static InWater,
}

impl WalkerItem<'_, '_> {
    /// Reuse the physics snapshot type without running a second movement step.
    fn pose(&self) -> PlayerMotion {
        PlayerMotion::builder()
            .position(self.position.curr)
            .velocity(self.velocity.0)
            .on_ground(self.grounded.0)
            .in_water(self.water.0)
            .build()
    }
}

/// Each body owns its baseline and partial stride. Replay never advances these clocks.
#[derive(Component, TypedBuilder)]
pub(super) struct Gait {
    #[builder(default)]
    previous: Option<PlayerMotion>,
    #[builder(default)]
    distance: f32,
    #[builder(default)]
    idle: f32,
    #[builder(default)]
    cooldown: f32,
    #[builder(default)]
    airborne: f32,
    #[builder(default)]
    peak: f32,
}

impl Default for Gait {
    /// First observation establishes a silent baseline.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl Gait {
    const INTERVAL: f32 = 0.16;
    const MIN_FALL: f32 = 3.;

    /// Refresh the pre-step velocity. A changed pose between ticks is a correction,
    /// not swept travel, and must not arm a landing with a stale descent.
    pub(super) fn before(
        mut players: Query<'_, '_, (Walker, &mut Self), With<LocalPlayer>>,
    ) {
        for (body, mut gait) in &mut players {
            let pose = body.pose();
            if let Some(previous) = gait.previous {
                if previous.position != pose.position
                    || previous.on_ground != pose.on_ground
                    || previous.in_water != pose.in_water
                {
                    *gait = Self::default();
                } else {
                    gait.previous = Some(pose);
                }
            }
        }
    }

    /// Count only the actual local sweep, once per fixed tick even on a slow render frame.
    pub(super) fn local(
        mut players: Query<
            '_,
            '_,
            (Entity, Walker, &MoveIntent, &mut Self),
            With<LocalPlayer>,
        >,
        time: Res<'_, Time<Fixed>>,
        mode: Res<'_, CameraMode>,
        ground: Ground<'_, '_>,
        mut impacts: ResMut<'_, Impacts>,
    ) {
        for (player, body, intent, mut gait) in &mut players {
            let pos = body.position;
            if *mode != CameraMode::Player
                || !ground.loaded(pos.curr)
                || pos.curr.xz().distance_squared(pos.prev.xz()) > 0.5 * 0.5
                || gait.previous.is_some_and(|last| last.position != pos.prev)
            {
                *gait = Self::default();
                continue;
            }
            if let Some((kind, gain)) =
                gait.advance(body.pose(), time.delta_secs(), intent.sprint)
            {
                impacts.footfall(
                    &ground,
                    pos.curr,
                    Cause::Foot {
                        player,
                        kind,
                        local: true,
                    },
                    gain,
                    None,
                );
            }
        }
    }

    /// Interpolated players have no local fixed step. Reject stale packets, repeated
    /// positions and jumps across missing history instead of guessing a stride.
    pub(super) fn remote(
        mut players: Query<
            '_,
            '_,
            (Entity, Walker, &RemoteInterpolator, &Visibility, &mut Self),
            Without<LocalPlayer>,
        >,
        listener: Listener<'_, '_>,
        ground: Ground<'_, '_>,
        mut impacts: ResMut<'_, Impacts>,
    ) {
        let dt = listener.time.delta_secs();
        let eye = listener.eye();
        for (player, body, timeline, visibility, mut gait) in &mut players {
            let pose = body.pose();
            if *visibility == Visibility::Hidden
                // Do not carry a partial stride or a descent across the hearing boundary.
                || eye.is_none_or(|eye| pose.position.distance_squared(eye) > Impacts::RANGE.powi(2))
                || !ground.loaded(pose.position)
                || !timeline.continuous()
            {
                *gait = Self::default();
                continue;
            }
            if dt > 0.25
                || gait.previous.is_some_and(|last| {
                    let delta = last.position.distance_squared(pose.position);
                    delta == 0. || delta > (6. * dt + 0.25).powi(2)
                })
            {
                *gait = Self::default();
            }
            let sprint = pose.velocity.xz().length_squared() >= 25.;
            if let Some((kind, gain)) = gait.advance(pose, dt, sprint) {
                impacts.footfall(
                    &ground,
                    pose.position,
                    Cause::Foot {
                        player,
                        kind,
                        local: false,
                    },
                    gain,
                    // Use the same pose for hearing range and pending-queue admission.
                    eye,
                );
            }
        }
    }

    /// Integrate dry ground travel or airborne time, never both. A landing uses
    /// the pre-collision downward peak because the sweep clears vertical velocity.
    fn advance(
        &mut self,
        pose: PlayerMotion,
        dt: f32,
        sprint: bool,
    ) -> Option<(MovementCue, f32)> {
        let previous = self.previous.replace(pose)?;
        self.cooldown = (self.cooldown - dt).max(0.);
        if pose.in_water || previous.in_water || dt <= 0. {
            *self = Self::default();
            return None;
        }
        if !pose.on_ground {
            self.distance = 0.;
            self.idle = 0.;
            self.airborne += dt;
            self.peak =
                self.peak.max(-pose.velocity.y).max(-previous.velocity.y);
            return None;
        }
        if !previous.on_ground {
            let peak = self.peak.max(-previous.velocity.y);
            let armed = self.airborne + f32::EPSILON >= 2. * PLAYER_FIXED_DT;
            self.airborne = 0.;
            self.peak = 0.;
            self.distance = 0.;
            if armed && peak >= Self::MIN_FALL {
                self.cooldown = Self::INTERVAL;
                let force = ((peak - Self::MIN_FALL) / (12. - Self::MIN_FALL))
                    .clamp(0., 1.);
                return Some((MovementCue::Land, 0.65 + 0.35 * force));
            }
            return None;
        }

        let travel = pose.position.xz().distance(previous.position.xz());
        if travel < 0.35 * dt {
            self.idle += dt;
            if self.idle >= 0.25 {
                self.distance = 0.;
            }
            return None;
        }
        self.idle = 0.;
        self.distance += travel;
        let stride = if sprint { 1.85 } else { 1.65 };
        if self.distance < stride {
            return None;
        }
        // Consume the step even during cooldown. Never catch up with a burst later.
        self.distance %= stride;
        if self.cooldown > 0. {
            return None;
        }
        self.cooldown = Self::INTERVAL;
        Some((MovementCue::Step, 1.))
    }
}

impl Impacts {
    /// Resolve contact at the triggering pose, before the next fixed tick can change terrain.
    fn footfall(
        &mut self,
        ground: &Ground<'_, '_>,
        feet: Vec3,
        cause: Cause,
        gain: f32,
        eye: Option<Vec3>,
    ) {
        if let Some((state, point)) = ground.contact(feet) {
            self.push(
                Impact::builder()
                    .cause(cause)
                    .state(state)
                    .point(point)
                    .gain(gain)
                    .build(),
                eye,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a motion boundary with no input intent or render offset involved.
    fn pose(x: f32, grounded: bool, speed: f32) -> PlayerMotion {
        PlayerMotion::builder()
            .position(Vec3::new(x, 1., 0.5))
            .velocity(Vec3::NEG_Y * speed)
            .on_ground(grounded)
            .in_water(false)
            .build()
    }

    /// Dropping one small step, jumping out of water and standing still never produce a landing.
    #[test]
    fn only_sustained_dry_descent_can_land_once() {
        for (frames, speed, wet, expected) in [
            (1, 9., false, None),
            (2, 2.99, false, None),
            (5, 10., true, None),
            (2, 3., false, Some(0.65)),
            (3, 7.5, false, Some(0.825)),
            (4, 18., false, Some(1.)),
        ] {
            let mut gait = Gait::default();
            let mut update = |pose| gait.advance(pose, PLAYER_FIXED_DT, false);
            assert!(update(pose(0., true, 0.)).is_none());
            for n in 0..frames {
                let mut falling = pose(n as f32 * 0.1, false, speed);
                falling.in_water = wet;
                assert_eq!(update(falling), None);
            }
            let landing = update(pose(0.6, true, 0.));
            match expected {
                Some(level) => {
                    let (kind, gain) = landing.expect("dry landing");
                    assert_eq!(kind, MovementCue::Land);
                    assert!((gain - level).abs() < 1e-6);
                },
                None => assert!(landing.is_none()),
            }
            assert!(update(pose(0.6, true, 0.)).is_none());
        }
    }

    /// Wall contact and slow motion do not build distance; sprinting has its own longer stride.
    #[test]
    fn idle_and_cooldown_discard_stale_steps_but_short_pauses_keep_distance() {
        let mut gait = Gait::default();
        let mut walk = |x, sprint| {
            gait.advance(pose(x, true, 0.), PLAYER_FIXED_DT, sprint)
        };
        for x in 0..=8 {
            assert!(walk(x as f32 * 0.2, false).is_none());
        }
        for _ in 0..8 {
            assert!(walk(1.6, false).is_none());
        }
        for x in 0..=9 {
            assert!(walk(1.6 + x as f32 * 0.2, true).is_none());
        }
        assert!(walk(3.41, true).is_none());
        assert_eq!(walk(3.5, true), Some((MovementCue::Step, 1.)));
        for x in [4., 4.5, 5., 5.5, 5.51, 5.52] {
            assert!(walk(x, false).is_none(), "no accumulated burst");
        }
        // The 0.01-block shuffle is below 0.35 blocks/s, so it is excluded.
        assert!((gait.distance - 0.39).abs() < 1e-5);
    }
}
