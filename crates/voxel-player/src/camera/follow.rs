//! Positions the player lens without changing the eye ray used for interaction.
use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_physics::{Ray, VoxelCollider};
use voxel_world::{ReadVoxels, VoxelReader};

use super::PlayerLens;
use crate::{CameraMode, Player, PlayerView, ShoulderSide};

/// Camera input and terrain for the single player-controlled lens.
#[derive(SystemParam)]
pub(crate) struct FollowCamera<'w, 's> {
    mode: Res<'w, CameraMode>,
    view: Res<'w, PlayerView>,
    side: Res<'w, ShoulderSide>,
    time: Res<'w, Time<Virtual>>,
    world: VoxelReader<'w, 's>,
    /// Sideways shoulder offset, retained only while the shoulder lens is active.
    lateral: Local<'s, Option<f32>>,
    /// Obstacle-limited distance, retained while either third-person lens is active.
    distance: Local<'s, Option<f32>>,
}

impl FollowCamera<'_, '_> {
    /// Restores eye height in first person or sweeps the entire eye-to-camera segment in third person.
    pub(crate) fn position(
        mut follow: FollowCamera<'_, '_>,
        players: Query<'_, '_, &Transform, With<Player>>,
        mut cameras: Query<'_, '_, (&mut Transform, &Projection), PlayerLens>,
    ) {
        let spectating = *follow.mode == CameraMode::Spectator;
        if spectating || *follow.view != PlayerView::Shoulder {
            *follow.lateral = None;
        }
        // Rear and shoulder share the eased distance, so switching between them never pops outward.
        if spectating || *follow.view == PlayerView::First {
            *follow.distance = None;
        }
        // Fixed-view rendering benchmarks can pose the first-person lens between mode transitions.
        if spectating
            || (*follow.view == PlayerView::First
                && !follow.view.is_changed()
                && !follow.mode.is_changed())
        {
            return;
        }
        let (Ok(feet), Ok((camera, projection))) =
            (players.single(), cameras.single_mut())
        else {
            return;
        };
        let eye = Vec3::Y * Player::EYE_HEIGHT;
        let offset = if *follow.view == PlayerView::First {
            Vec3::ZERO
        } else {
            let Projection::Perspective(lens) = projection else {
                return;
            };
            follow.offset(feet.translation + eye, camera.rotation, lens)
        };
        camera
            .map_unchanged(|t| &mut t.translation)
            .set_if_neq(eye + offset);
    }

    /// Slides between shoulders in camera space, then limits that exact path by the near-plane radius.
    fn offset(
        &mut self,
        eye: Vec3,
        rotation: Quat,
        lens: &PerspectiveProjection,
    ) -> Vec3 {
        let dt = self.time.delta_secs();
        let local = if *self.view == PlayerView::Shoulder {
            let target = match *self.side {
                ShoulderSide::Right => 0.75_f32,
                ShoulderSide::Left => -0.75_f32,
            };
            let lateral = self.lateral.get_or_insert(target);
            // Cross 1.5 blocks in 200 ms, including when switching direction halfway through.
            let step = 7.5 * dt;
            *lateral = target.clamp(*lateral - step, *lateral + step);
            Vec3::new(*lateral, 0., 4.)
        } else {
            Vec3::Z * 4.5
        };
        let length = local.length();
        let dir = rotation * (local / length);
        let half_height = lens.near * (0.5 * lens.fov).tan();
        let radius =
            Vec3::new(half_height * lens.aspect_ratio, half_height, lens.near)
                .length();
        let safe = VoxelCollider::new(&self.world.view()).clearance(
            Ray { origin: eye, dir },
            length,
            radius,
        );
        // Retract immediately on contact. Only outward travel is smoothed after the wall clears.
        let distance =
            self.distance.map_or(safe, |last| safe.min(last + 8. * dt));
        *self.distance = Some(distance);
        dir * distance
    }
}
