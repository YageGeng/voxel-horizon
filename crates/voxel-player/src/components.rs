//! Player and camera components.

use bevy::prelude::*;

/// The player body; its transform is at the feet.
#[derive(Clone, Copy, Component, Debug, Default)]
#[require(Velocity, OnGround, PhysicsPos, MoveIntent, Look)]
pub struct Player;

impl Player {
    /// Downward acceleration.
    pub const GRAVITY: f32 = 32.0;

    /// Fastest fall speed.
    pub const TERMINAL_SPEED: f32 = 60.0;

    /// Upward speed at jump start; reaches about 1.27 blocks.
    pub const JUMP_SPEED: f32 = 9.0;

    /// Walking speed.
    pub const WALK_SPEED: f32 = 4.3;

    /// Sprinting speed.
    pub const SPRINT_SPEED: f32 = 5.6;

    /// Maximum obstacle height a grounded player can step onto without jumping.
    pub const STEP_HEIGHT: f32 = 0.6;

    /// Horizontal acceleration on the ground.
    pub const GROUND_ACCEL: f32 = 40.0;

    /// Horizontal acceleration in the air.
    pub const AIR_ACCEL: f32 = 8.0;

    /// Camera height above the feet.
    pub const EYE_HEIGHT: f32 = 1.62;

    /// Half size of the player's collision box (1.8 tall, 0.6 wide).
    pub const HALF_EXTENTS: Vec3 = Vec3::new(0.3, 0.9, 0.3);

    /// Radians of view rotation per pixel of mouse motion.
    pub const MOUSE_SENSITIVITY: f32 = 0.002;
}

/// Velocity in blocks per second.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Velocity(pub Vec3);

/// Whether the last physics step ended standing on something.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct OnGround(pub bool);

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
}

/// Perspective of the player-controlled camera, retained during spectator mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub enum PlayerView {
    /// Eye-level camera with the local right arm.
    #[default]
    First,
    /// Follow the player from behind, shortening the distance near solid terrain.
    Rear,
    /// Follow from the selected shoulder while keeping interaction at the player's eyes.
    Shoulder,
}

/// Preferred shoulder, retained across player perspectives and spectator mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub enum ShoulderSide {
    /// Place the camera to the player's right.
    #[default]
    Right,
    /// Place the camera to the player's left.
    Left,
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
