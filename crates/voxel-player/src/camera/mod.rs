//! Rendered transforms, camera orientation and spectator switching.

mod aim;
mod follow;

pub(crate) use aim::AimProjection;
pub(crate) use follow::FollowCamera;

use bevy::camera_controller::free_camera::FreeCameraState;
use bevy::prelude::*;
use voxel_world::StreamingAnchor;

use crate::{
    CameraMode, Look, PhysicsPos, Player, PlayerCamera, PlayerView,
    ShoulderSide, SpectatorCamera,
};

/// Cameras toggled by F4.
type Cameras<'a> = (
    Entity,
    &'a mut Camera,
    &'a mut Transform,
    &'a GlobalTransform,
    Option<&'a mut FreeCameraState>,
    Has<SpectatorCamera>,
);

/// Either of the two world cameras.
type AnyCamera = Or<(With<PlayerCamera>, With<SpectatorCamera>)>;

/// Selects a player lens independently from the transform at the player’s feet.
type PlayerLens = (With<PlayerCamera>, Without<Player>);

impl PhysicsPos {
    /// Places the player between the last two fixed steps and orients the
    /// first-person camera.
    pub(crate) fn interpolate(
        fixed: Res<'_, Time<Fixed>>,
        mut players: Query<
            '_,
            '_,
            (&PhysicsPos, &Look, &mut Transform),
            With<Player>,
        >,
        mut cameras: Query<'_, '_, &mut Transform, PlayerLens>,
    ) {
        let t = fixed.overstep_fraction();
        for (pos, look, transform) in &mut players {
            transform
                .map_unchanged(|t| &mut t.translation)
                .set_if_neq(pos.prev.lerp(pos.curr, t));
            for camera in &mut cameras {
                camera
                    .map_unchanged(|t| &mut t.rotation)
                    .set_if_neq(look.rotation());
            }
        }
    }
}

impl PlayerView {
    /// F5 cycles perspectives; U changes the remembered side only while the shoulder camera is active.
    pub(crate) fn toggle(
        mut view: ResMut<'_, Self>,
        mut side: ResMut<'_, ShoulderSide>,
        keys: Res<'_, ButtonInput<KeyCode>>,
        mode: Res<'_, CameraMode>,
    ) {
        if *mode != CameraMode::Player {
            return;
        }
        // Process at most one transition for a chord, independent of the order of key events.
        if keys.just_pressed(KeyCode::F5) {
            *view = match *view {
                Self::First => Self::Rear,
                Self::Rear => Self::Shoulder,
                Self::Shoulder => Self::First,
            };
            tracing::info!("player perspective changed to {:?}", *view);
        } else if *view == Self::Shoulder && keys.just_pressed(KeyCode::KeyU) {
            *side = match *side {
                ShoulderSide::Right => ShoulderSide::Left,
                ShoulderSide::Left => ShoulderSide::Right,
            };
            tracing::info!("shoulder camera switched to {:?}", *side);
        }
    }
}

impl CameraMode {
    /// The other mode.
    fn flipped(self) -> Self {
        match self {
            CameraMode::Player => CameraMode::Spectator,
            CameraMode::Spectator => CameraMode::Player,
        }
    }

    /// F4 switches between the player camera and the free spectator camera;
    /// streaming follows whichever camera is active.
    pub(crate) fn toggle(
        mut commands: Commands<'_, '_>,
        keys: Res<'_, ButtonInput<KeyCode>>,
        mut mode: ResMut<'_, CameraMode>,
        mut cameras: Query<'_, '_, Cameras<'_>, AnyCamera>,
    ) {
        if !keys.just_pressed(KeyCode::F4) {
            return;
        }
        *mode = mode.flipped();
        let spectating = *mode == CameraMode::Spectator;
        let player_view = cameras
            .iter()
            .find(|c| !c.5)
            .map(|c| c.3.compute_transform());
        for (entity, mut camera, mut transform, _, state, is_spectator) in
            &mut cameras
        {
            let active = is_spectator == spectating;
            camera.is_active = active;
            if is_spectator
                && active
                && let Some(view) = player_view
            {
                *transform = view;
            }
            if let Some(mut state) = state {
                state.enabled = active;
                // Start from the current view so the first mouse move does
                // not snap back to the controller's old angles.
                let (yaw, pitch, _) =
                    transform.rotation.to_euler(EulerRot::YXZ);
                state.yaw = yaw;
                state.pitch = pitch;
            }
            if active {
                commands
                    .entity(entity)
                    .insert((StreamingAnchor, IsDefaultUiCamera));
            } else {
                commands
                    .entity(entity)
                    .remove::<(StreamingAnchor, IsDefaultUiCamera)>();
            }
        }
        tracing::info!("camera mode: {:?}", *mode);
    }
}
