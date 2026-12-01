//! Rendered transforms, camera orientation and spectator switching.

use bevy::camera_controller::free_camera::FreeCameraState;
use bevy::prelude::*;
use voxel_world::StreamingAnchor;

use crate::{
    CameraMode, Look, PhysicsPos, Player, PlayerCamera, SpectatorCamera,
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
        mut cameras: Query<
            '_,
            '_,
            &mut Transform,
            (With<PlayerCamera>, Without<Player>),
        >,
    ) {
        let t = fixed.overstep_fraction();
        for (pos, look, mut transform) in &mut players {
            transform.translation = pos.prev.lerp(pos.curr, t);
            for mut camera in &mut cameras {
                camera.rotation = look.rotation();
            }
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
