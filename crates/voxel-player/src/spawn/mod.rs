//! Spawning the player and cameras.

mod chest;

pub(crate) use chest::StarterChest;

use bevy::camera_controller::free_camera::{FreeCamera, FreeCameraState};
use bevy::prelude::*;
use voxel_render::{CameraEnvironment, TerrainQuality};
use voxel_world::{Generator, StreamingAnchor};

use crate::{PhysicsPos, Player, PlayerCamera, SpectatorCamera};

impl Player {
    /// Free-camera state that ignores input: the controller reacts even on
    /// an inactive camera, so it stays off until F4 hands it control.
    fn disabled_controller() -> FreeCameraState {
        let mut state = FreeCameraState::default();
        state.enabled = false;
        state
    }

    /// Spawns the player above the surface at the world origin, with its
    /// first-person camera and an inactive spectator camera.
    pub(crate) fn spawn(
        mut commands: Commands<'_, '_>,
        generator: Res<'_, Generator>,
        quality: Option<Res<'_, TerrainQuality>>,
    ) {
        let msaa = quality.as_deref().copied().unwrap_or_default().msaa();
        let feet =
            Vec3::new(0.5, generator.0.surface_height(0, 0) as f32 + 1.0, 0.5);
        commands
            .spawn((
                Player,
                PhysicsPos {
                    prev: feet,
                    curr: feet,
                },
                Transform::from_translation(feet),
                Visibility::default(),
            ))
            .with_child((
                Camera3d::default(),
                msaa,
                PlayerCamera,
                IsDefaultUiCamera,
                StreamingAnchor,
                CameraEnvironment::bundle(),
                Transform::from_xyz(0.0, Player::EYE_HEIGHT, 0.0),
            ));
        commands.spawn((
            Camera3d::default(),
            msaa,
            Camera {
                is_active: false,
                ..default()
            },
            SpectatorCamera,
            FreeCamera::default(),
            Self::disabled_controller(),
            CameraEnvironment::bundle(),
            Transform::from_translation(feet + Vec3::Y * Player::EYE_HEIGHT),
        ));
        tracing::info!("player spawned at {}", feet);
    }
}
