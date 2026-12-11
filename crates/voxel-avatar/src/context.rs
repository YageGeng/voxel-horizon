//! What the avatar's animations read each frame: the player's state in YSM's units, and
//! what each hand holds and does. Reading never changes anything; the body's turn and the
//! hands' classification are the caller's state.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_state::DayTime;
use voxel_ysm::EntityState;

use super::state::Classifier;
use voxel_player::{
    ArmsOverride, CameraMode, Hand, HandGesture, HandSwing, HotbarSelection,
    InWater, Inventory, KnapArms, Look, MoveIntent, OnGround, PhysicsPos,
    PlayerView, Velocity,
};

/// Horizontal speed in blocks per second above which the body counts as moving.
const MOVING: f32 = 0.3;

/// The most the head turns from a standing body before the body follows, in radians.
const STANDING_TWIST: f32 = 50. * PI / 180.;

/// Beyond this angle between the view and the movement, the body walks backwards.
const BACKWARDS: f32 = 95. * PI / 180.;

/// How much of the way to its target the body turns per tick (1/20 s), as in Minecraft.
const TURN_PER_TICK: f32 = 0.3;

/// Game ticks in a day.
const DAY_TICKS: u64 = 24_000;

/// The body's yaw, which trails the view.
#[derive(Clone, Copy, Component, Debug, Default, PartialEq)]
pub(super) struct BodyYaw {
    /// The yaw in radians.
    pub yaw: f32,
    /// How fast it turned last frame, in degrees per second.
    pub speed: f32,
}

impl BodyYaw {
    /// `angle` wrapped into [-π, π).
    fn wrap(angle: f32) -> f32 {
        (angle + PI).rem_euclid(TAU) - PI
    }

    /// How far the view at `look_yaw` turns from the body, in [-π, π).
    pub(super) fn twist(self, look_yaw: f32) -> f32 {
        Self::wrap(look_yaw - self.yaw)
    }

    /// A body facing `yaw`, standing still.
    pub(super) fn facing(yaw: f32) -> Self {
        Self { yaw, speed: 0. }
    }

    /// Turns the body for one frame of `dt` seconds: toward its movement while moving
    /// (backwards when the view faces away), and only as far as keeps the view within 50° of
    /// it while standing.
    pub(super) fn follow(&mut self, look_yaw: f32, velocity: Vec3, dt: f32) {
        let before = self.yaw;
        let horizontal = velocity.xz();
        if horizontal.length() > MOVING {
            // Yaw 0 looks along -Z; positive yaw turns toward -X.
            let mut target = (-horizontal.x).atan2(-horizontal.y);
            if Self::wrap(target - look_yaw).abs() > BACKWARDS {
                target += PI;
            }
            let share = 1. - (1. - TURN_PER_TICK).powf(dt * 20.);
            self.yaw += Self::wrap(target - self.yaw) * share;
        }
        let twist = self.twist(look_yaw);
        if twist.abs() > STANDING_TWIST {
            self.yaw = look_yaw - STANDING_TWIST.copysign(twist);
        }
        self.yaw = Self::wrap(self.yaw);
        self.speed = if dt > 0. {
            Self::wrap(self.yaw - before).to_degrees() / dt
        } else {
            0.
        };
    }
}

/// The player's own components the animations read.
pub(super) type PlayerParts = (
    &'static OnGround,
    &'static InWater,
    &'static Velocity,
    &'static MoveIntent,
    &'static Look,
    &'static PhysicsPos,
);

/// The components that drive the hands of one player.
pub(super) type HandParts<'a> = (
    &'a Inventory,
    &'a HotbarSelection,
    &'a HandSwing,
    &'a HandGesture,
    &'a ArmsOverride,
);

/// A player's hands sampled at the current animation time.
pub(super) struct AvatarHands<'a> {
    parts: HandParts<'a>,
    now: Duration,
}

/// Everything besides the player's components that the animations read.
#[derive(SystemParam)]
pub(super) struct AvatarContext<'w> {
    /// Game time, which the hand clocks count in.
    time: Res<'w, Time<Virtual>>,
    /// Wall-clock time between rendered frames, including when simulation time is paused.
    real: Res<'w, Time<Real>>,
    /// Item definitions, once loaded.
    items: Option<Res<'w, voxel_assets::Items>>,
    /// Block tags, once loaded.
    blocks: Option<Res<'w, voxel_assets::Blocks>>,
    /// First or rear view.
    view: Res<'w, PlayerView>,
    /// Player or free camera.
    mode: Res<'w, CameraMode>,
    /// The time of day, when the world has one.
    day: Option<Res<'w, DayTime>>,
}

impl AvatarContext<'_> {
    /// Seconds since the last frame.
    pub(super) fn dt(&self) -> f32 {
        self.time.delta_secs()
    }

    /// The render-frame interval reported to model scripts.
    pub(super) fn render_dt(&self) -> f32 {
        self.real.delta_secs()
    }

    /// This frame's state of a player made of `parts` whose body has turned to `body`.
    pub(super) fn state(
        &self,
        (ground, water, velocity, intent, look, position): (
            &OnGround,
            &InWater,
            &Velocity,
            &MoveIntent,
            &Look,
            &PhysicsPos,
        ),
        body: BodyYaw,
        hands: &AvatarHands<'_>,
        local: bool,
    ) -> EntityState {
        let dt = self.dt();
        let speed = velocity.0.xz().length();
        let moving = speed > MOVING;
        let swing = hands.stroke(Hand::Main);
        let ticks = self.day.as_ref().map_or(0, |day| day.ticks);
        let tick = ticks % DAY_TICKS;
        let moved = velocity.0 * dt;
        EntityState::builder()
            .life_time(self.time.elapsed_secs())
            .delta_time(dt)
            .ground_speed(speed)
            .vertical_speed(velocity.0.y)
            .yaw_speed(body.speed)
            .head_pitch(look.pitch.to_degrees())
            .head_yaw(body.twist(look.yaw).to_degrees())
            .body_yaw(body.yaw.to_degrees())
            // Tick 0 is sunrise, which Bedrock's clock puts at a quarter day.
            .time_of_day((tick as f32 / DAY_TICKS as f32 + 0.25).fract())
            .swing_time(swing.unwrap_or(0.))
            .on_ground(ground.0)
            .in_water(water.0)
            .sprinting(intent.sprint && moving)
            .swimming(water.0 && !ground.0 && moving)
            .jumping(intent.jump)
            .first_person(local && self.through_eyes())
            .has_mainhand(hands.held(Hand::Main).is_some())
            .has_offhand(hands.held(Hand::Off).is_some())
            .swinging(swing.is_some())
            .position(position.curr)
            .position_delta(moved)
            .input(look.relative_input(moved))
            .view_yaw(look.yaw.to_degrees())
            .time_stamp(ticks as f32)
            .build()
    }

    /// Whether the camera looks out through the avatar's eyes.
    pub(super) fn through_eyes(&self) -> bool {
        self.view.through_eyes(*self.mode)
    }

    /// Samples the hand components of a particular player.
    pub(super) fn hands<'a>(&self, parts: HandParts<'a>) -> AvatarHands<'a> {
        AvatarHands {
            parts,
            now: self.time.elapsed(),
        }
    }

    /// The loaded content that classifies held items.
    pub(super) fn classifier(&self) -> Classifier<'_> {
        Classifier {
            items: self.items.as_ref().map(|items| &*items.0),
            blocks: self.blocks.as_ref().map(|blocks| &*blocks.0),
            reloaded: self
                .items
                .as_ref()
                .is_some_and(|items| items.is_changed())
                || self
                    .blocks
                    .as_ref()
                    .is_some_and(|blocks| blocks.is_changed()),
        }
    }
}

impl AvatarHands<'_> {
    /// Knapping's hold on the arms, if any.
    pub(super) fn knap(&self) -> Option<KnapArms> {
        self.parts.4.0
    }

    /// What `hand` holds.
    pub(super) fn held(&self, hand: Hand) -> Option<voxel_inventory::Item> {
        self.parts.0.held(hand, self.parts.1)
    }

    /// How far `hand` is through a swing: a knapping blow, the mining swing or a gesture.
    pub(super) fn stroke(&self, hand: Hand) -> Option<f32> {
        if let Some(knap) = self.knap() {
            return match (knap, hand) {
                (KnapArms::Blow { phase }, Hand::Main) => Some(phase),
                _ => None,
            };
        }
        let swing = (hand == Hand::Main)
            .then(|| self.parts.2.phase(self.now))
            .flatten();
        swing.or_else(|| {
            self.parts
                .3
                .phase(self.now)
                .filter(|&(_, by, _)| by == hand)
                .map(|(_, _, phase)| phase)
        })
    }

    /// What the hands hold (main, off).
    pub(super) fn items(&self) -> [Option<voxel_inventory::Item>; 2] {
        [self.held(Hand::Main), self.held(Hand::Off)]
    }

    /// How far each hand is through a stroke (main, off).
    pub(super) fn strokes(&self) -> [Option<f32>; 2] {
        [self.stroke(Hand::Main), self.stroke(Hand::Off)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moving turns the body toward the movement; standing lets the view turn 50° first.
    #[test]
    fn body_follows_movement_and_lags_when_still() {
        let east = -PI / 2.;
        let mut body = BodyYaw::facing(0.);
        for _ in 0..120 {
            body.follow(east, Vec3::new(4., 0., 0.), 1. / 60.);
        }
        assert!((body.yaw - east).abs() < 1e-3, "{}", body.yaw);
        let mut body = BodyYaw::facing(0.);
        body.follow(30f32.to_radians(), Vec3::ZERO, 1. / 60.);
        assert_eq!(body.yaw, 0.);
        body.follow(80f32.to_radians(), Vec3::ZERO, 1. / 60.);
        assert!((body.yaw - 30f32.to_radians()).abs() < 1e-5, "{}", body.yaw);
    }

    /// Walking away from the view turns the body to face the view, walking backwards.
    #[test]
    fn walking_backwards_keeps_facing_the_view() {
        let mut body = BodyYaw::facing(0.);
        for _ in 0..120 {
            body.follow(0., Vec3::new(0., 0., 4.), 1. / 60.);
        }
        assert!(body.yaw.abs() < 1e-3, "{}", body.yaw);
    }
}
