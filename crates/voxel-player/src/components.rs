//! Player and camera components.

use bevy::prelude::*;
use std::time::Duration;
use voxel_core::PlayerId;

use crate::{HandGesture, HandSwing, HotbarSelection, Inventory, Mining};

/// The player body; its transform is at the feet.
#[derive(Clone, Copy, Component, Debug, Default)]
#[require(
    Velocity,
    OnGround,
    InWater,
    PhysicsPos,
    MoveIntent,
    Look,
    PlayerIdentity,
    Inventory,
    HotbarSelection,
    HandSwing,
    HandGesture,
    // The model and the fallback material sound refer to this same wearer.
    MovementSounds,
    Mining
)]
pub struct Player;

/// The two kinds of contact a model can supply instead of the material system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovementCue {
    Step,
    Land,
}

/// Successful playback times on one wearer. Despawning the player retires both clocks.
#[derive(Component, Default)]
pub struct MovementSounds {
    step: Option<Duration>,
    land: Option<Duration>,
}

impl MovementSounds {
    /// Check one contact independently of the other, on the common presentation clock.
    pub fn recent(&self, cue: MovementCue, now: Duration) -> bool {
        let last = match cue {
            MovementCue::Step => self.step,
            MovementCue::Land => self.land,
        };
        last.is_some_and(|t| now.saturating_sub(t) < Duration::from_millis(120))
    }

    /// Reserve the short deduplication window only once a voice has actually started.
    pub fn record(&mut self, cue: MovementCue, now: Duration) {
        match cue {
            MovementCue::Step => self.step = Some(now),
            MovementCue::Land => self.land = Some(now),
        }
    }
}

/// The client-controlled player that owns input, the camera and the HUD.
#[derive(Clone, Copy, Component, Debug, Default, Eq, PartialEq)]
#[require(VisualOffset)]
pub struct LocalPlayer;

/// Render-only displacement left by a correction to the local physics state.
#[derive(Component, Default)]
pub struct VisualOffset(pub Vec3);

/// A player's stable identity across world visits.
#[derive(Clone, Component, Debug, Eq, Hash, PartialEq)]
pub struct PlayerIdentity(pub PlayerId);

impl Default for PlayerIdentity {
    /// The identity of a standalone player.
    fn default() -> Self {
        Self(PlayerId::local())
    }
}

/// The identity assigned to the player controlled by this client.
#[derive(Clone, Debug, Resource)]
pub struct LocalIdentity(pub PlayerId);

impl Default for LocalIdentity {
    /// The identity used for single-player sessions.
    fn default() -> Self {
        Self(PlayerId::local())
    }
}

// Keep the component API backed by the shared simulation constants.
impl Player {
    /// Downward acceleration.
    pub const GRAVITY: f32 = voxel_physics::PlayerMotion::GRAVITY;

    /// Fastest fall speed.
    pub const TERMINAL_SPEED: f32 = voxel_physics::PlayerMotion::TERMINAL_SPEED;

    /// Upward speed at jump start; reaches about 1.27 blocks.
    pub const JUMP_SPEED: f32 = voxel_physics::PlayerMotion::JUMP_SPEED;

    /// Walking speed.
    pub const WALK_SPEED: f32 = voxel_physics::PlayerMotion::WALK_SPEED;

    /// Sprinting speed.
    pub const SPRINT_SPEED: f32 = voxel_physics::PlayerMotion::SPRINT_SPEED;

    /// Maximum obstacle height a grounded player can step onto without jumping.
    pub const STEP_HEIGHT: f32 = voxel_physics::PlayerMotion::STEP_HEIGHT;

    /// Horizontal acceleration on the ground.
    pub const GROUND_ACCEL: f32 = voxel_physics::PlayerMotion::GROUND_ACCEL;

    /// Horizontal acceleration in the air.
    pub const AIR_ACCEL: f32 = voxel_physics::PlayerMotion::AIR_ACCEL;

    /// Camera height above the feet.
    pub const EYE_HEIGHT: f32 = 1.62;

    /// Half size of the player's collision box (1.8 tall, 0.6 wide).
    pub const HALF_EXTENTS: Vec3 = voxel_physics::PlayerMotion::HALF_EXTENTS;

    /// Radians of view rotation per pixel of mouse motion.
    pub const MOUSE_SENSITIVITY: f32 = 0.002;

    /// Vanilla 0.8-per-tick water drag as a continuous decay rate: -ln(0.8) × 20 per second.
    pub const WATER_DRAG: f32 = voxel_physics::PlayerMotion::WATER_DRAG;

    /// Steady swimming speed: vanilla moves before its drag, so the 0.02-per-tick stroke on a
    /// 0.98 input settles at 0.098 blocks per tick.
    pub const SWIM_SPEED: f32 = voxel_physics::PlayerMotion::SWIM_SPEED;

    /// Steady rise while jumping in water: vanilla 0.04 per tick, less its 0.005 gravity,
    /// settles at 0.175 blocks moved per tick.
    pub const SWIM_UP_SPEED: f32 = voxel_physics::PlayerMotion::SWIM_UP_SPEED;

    /// Steady sinking speed under the vanilla 0.005-per-tick water gravity.
    pub const SINK_SPEED: f32 = voxel_physics::PlayerMotion::SINK_SPEED;

    /// Steady drift of the vanilla 0.014-per-tick current along a full-strength flow, 0.07
    /// blocks moved per tick.
    pub const CURRENT_SPEED: f32 = voxel_physics::PlayerMotion::CURRENT_SPEED;

    /// Deepest water a grounded player still jumps out of normally, vanilla 0.4.
    pub const WADE_DEPTH: f32 = voxel_physics::PlayerMotion::WADE_DEPTH;

    /// How far above a swimmer the way must be clear for a hop onto the shore.
    pub const SHORE_HOP_HEIGHT: f32 =
        voxel_physics::PlayerMotion::SHORE_HOP_HEIGHT;

    /// Upward speed of a hop out of water against a wall, vanilla 0.3 per tick.
    pub const SHORE_HOP_SPEED: f32 =
        voxel_physics::PlayerMotion::SHORE_HOP_SPEED;
}

/// Velocity in blocks per second.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Velocity(pub Vec3);

/// Whether the last physics step ended standing on something.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct OnGround(pub bool);

/// Whether the last physics step touched water, for the swimming animations.
#[derive(Clone, Copy, Component, Debug, Default, PartialEq, Eq)]
pub struct InWater(pub bool);

/// Feet position at the previous and the latest fixed step, for
/// interpolating the rendered position between steps.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct PhysicsPos {
    /// Position after the previous fixed step.
    pub prev: Vec3,
    /// Position after the latest fixed step.
    pub curr: Vec3,
}

/// Movement requested by input this frame.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct MoveIntent {
    /// x: strafe right, y: forward; each in -1..=1.
    pub wish: Vec2,
    /// Jump held.
    pub jump: bool,
    /// Sprint held.
    pub sprint: bool,
}

/// View direction in radians.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Look {
    /// Rotation about +Y; 0 looks along -Z.
    pub yaw: f32,
    /// Rotation about the camera's right axis; positive looks up.
    pub pitch: f32,
}

impl Look {
    /// Camera rotation for this view direction.
    #[must_use]
    pub fn rotation(self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    /// Unit view direction.
    #[must_use]
    pub fn direction(self) -> Vec3 {
        self.rotation() * Vec3::NEG_Z
    }

    /// `displacement`'s horizontal part along this view as unit components, x to the
    /// right and y forward (the convention of [`MoveIntent::wish`]); zero when it is under
    /// 1e-4 blocks.
    #[must_use]
    pub fn relative_input(self, displacement: Vec3) -> Vec2 {
        let local = Quat::from_rotation_y(-self.yaw) * displacement;
        let input = Vec2::new(local.x, -local.z);
        if input.length() < 1e-4 {
            Vec2::ZERO
        } else {
            input.normalize()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;

    /// Movement is split along the view: forward and right are positive, standing is zero.
    #[test]
    fn input_is_relative_to_the_view() {
        let near =
            |a: Vec2, b: Vec2| assert!((a - b).length() < 1e-4, "{a} != {b}");
        near(
            Look::default().relative_input(Vec3::new(0., 0., -0.1)),
            Vec2::new(0., 1.),
        );
        near(
            Look::default().relative_input(Vec3::new(0.1, 0., 0.)),
            Vec2::new(1., 0.),
        );
        near(
            Look {
                yaw: FRAC_PI_2,
                pitch: 0.,
            }
            .relative_input(Vec3::new(-0.1, 0., 0.)),
            Vec2::new(0., 1.),
        );
        near(
            Look { yaw: 1., pitch: 0. }.relative_input(Vec3::new(0., 0.5, 0.)),
            Vec2::ZERO,
        );
        near(
            Look { yaw: 1., pitch: 0. }.relative_input(Vec3::ZERO),
            Vec2::ZERO,
        );
    }
}

/// Perspective of the player-controlled camera, retained during spectator mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub enum PlayerView {
    /// Eye-level camera, looking out through the avatar's eyes.
    #[default]
    First,
    /// Follow the player from behind, shortening the distance near solid terrain.
    Rear,
    /// Face the player from in front, as the rear view does from behind; only screens that
    /// preview the player model use it.
    Front,
}

/// The view a screen that took over the camera (such as the model screen) puts back when it
/// closes; saving writes it in place of the screen's view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub struct ViewToRestore(pub Option<PlayerView>);

impl PlayerView {
    /// Whether the player camera looks through the avatar's eyes: first person while the
    /// player camera, not the spectator, is in control.
    #[must_use]
    pub fn through_eyes(self, mode: CameraMode) -> bool {
        self == Self::First && mode == CameraMode::Player
    }
}

/// The player-controlled world camera (child of the player).
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct PlayerCamera;

/// The free-flying debug camera.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct SpectatorCamera;

/// Which camera is in control.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub enum CameraMode {
    /// First person; the player moves.
    #[default]
    Player,
    /// Free camera; the player stands still.
    Spectator,
}
