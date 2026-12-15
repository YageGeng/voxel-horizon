//! Rendered transforms, camera orientation and spectator switching.

mod follow;

pub(crate) use follow::FollowCamera;

use bevy::camera_controller::free_camera::FreeCameraState;
use bevy::prelude::*;
use voxel_ui::GameSettings;
use voxel_world::StreamingAnchor;

use crate::{
    CameraMode, Look, PhysicsPos, Player, PlayerCamera, PlayerView,
    SpectatorCamera,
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

impl PlayerCamera {
    /// Points the player and spectator lenses at the chosen field of view.
    pub(crate) fn apply_fov(
        settings: Res<'_, GameSettings>,
        mut lenses: Query<'_, '_, &mut Projection, AnyCamera>,
    ) {
        let fov = settings.fov.to_radians();
        for mut projection in &mut lenses {
            // Preserve Bevy change detection when the lens already matches.
            if let Projection::Perspective(lens) =
                projection.bypass_change_detection()
                && ((lens.fov - fov).abs() > f32::EPSILON || lens.far < 3072.)
            {
                // Include the largest distant terrain ring in frustum culling.
                lens.far = lens.far.max(3072.);
                lens.fov = fov;
                projection.set_changed();
            }
        }
    }
}

impl PhysicsPos {
    /// Interpolates every player between fixed steps and orients the local player camera:
    /// along the view, or back at the player in the front view.
    pub(crate) fn interpolate(
        fixed: Res<'_, Time<Fixed>>,
        time: Res<'_, Time>,
        view: Res<'_, PlayerView>,
        mut players: Query<
            '_,
            '_,
            (
                &PhysicsPos,
                &Look,
                &mut Transform,
                Option<&mut crate::VisualOffset>,
            ),
            With<Player>,
        >,
        mut cameras: Query<'_, '_, &mut Transform, PlayerLens>,
    ) {
        let t = fixed.overstep_fraction();
        for (pos, look, transform, offset) in &mut players {
            let local = offset.is_some();
            // Smooth the rendered feet only, keeping collisions at the corrected position.
            let correction = offset.map_or(Vec3::ZERO, |mut offset| {
                offset.0 *= (-time.delta_secs() / 0.10).exp();
                offset.0
            });
            // Interpolate the displacement. A weighted sum can round two
            // identical feet positions below the floor or into a neighbouring
            // biome, blacking out the held model for just one frame.
            transform
                .map_unchanged(|t| &mut t.translation)
                .set_if_neq(pos.prev.lerp_monotonic(pos.curr, t) + correction);
            if !local {
                continue;
            }
            // Turning the lens half way round about its own up axis keeps the view's tilt,
            // and makes the follow offset (along the lens's back) land in front.
            let rotation = if *view == PlayerView::Front {
                look.rotation() * Quat::from_rotation_y(std::f32::consts::PI)
            } else {
                look.rotation()
            };
            for camera in &mut cameras {
                camera
                    .map_unchanged(|t| &mut t.rotation)
                    .set_if_neq(rotation);
            }
        }
    }
}

impl PlayerView {
    /// F5 switches between first person and the rear view while the player camera is active.
    pub(crate) fn toggle(
        mut view: ResMut<'_, Self>,
        mode: Res<'_, CameraMode>,
    ) {
        if *mode != CameraMode::Player {
            return;
        }
        *view = match *view {
            Self::First => Self::Rear,
            Self::Rear | Self::Front => Self::First,
        };
        tracing::info!("player perspective changed to {:?}", *view);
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
    /// streaming and spatial listening follow the active camera. The render crate gives the interface
    /// to the camera that presents the frame.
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
                    .insert((StreamingAnchor, voxel_audio::GAME_LISTENER));
            } else {
                commands
                    .entity(entity)
                    .remove::<(StreamingAnchor, SpatialListener)>();
            }
        }
        tracing::info!("camera mode: {:?}", *mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// A stationary player's light and biome lookup must never sample the block
    /// below a level floor or the column just across an integer boundary.
    #[test]
    fn stationary_interpolation_keeps_the_held_item_in_its_cell() {
        let mut world = World::new();
        let mut fixed = Time::<Fixed>::from_hz(30.);
        // This phase rounded 578.0 down to 577.99994 with the weighted sum.
        fixed.accumulate_overstep(std::time::Duration::from_micros(350));
        world.insert_resource(fixed);
        world.insert_resource(Time::<()>::default());
        world.insert_resource(PlayerView::First);
        let feet = Vec3::new(578., 578., -32.);
        let id = world
            .spawn((
                Player,
                crate::LocalPlayer,
                Transform::default(),
                PhysicsPos {
                    prev: feet,
                    curr: feet,
                },
            ))
            .id();
        world.run_system_once(PhysicsPos::interpolate).unwrap();
        assert_eq!(
            world.get::<Transform>(id).unwrap().translation.floor(),
            feet
        );
    }
}
