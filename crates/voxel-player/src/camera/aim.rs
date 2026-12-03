//! The HUD and avatar consume the same projection of the gameplay hit.
use bevy::prelude::*;
use voxel_world::{ReadVoxels, VoxelReader};

use crate::{CameraMode, PlayerCamera, PlayerView, Target};

/// A projected position is in viewport-local normalized device coordinates, with positive Y up.
#[derive(Clone, Copy, Default, PartialEq, Resource)]
pub(crate) enum AimProjection {
    #[default]
    Centered,
    Visible(Vec2),
    Obstructed(Vec2),
}

impl AimProjection {
    /// Resolves the rendering lens's sightline without altering the eye's target or reach.
    pub(crate) fn update(
        view: Res<'_, PlayerView>,
        mode: Res<'_, CameraMode>,
        target: Res<'_, Target>,
        cameras: Query<'_, '_, (&Camera, &GlobalTransform), With<PlayerCamera>>,
        world: VoxelReader<'_, '_>,
        mut projection: ResMut<'_, Self>,
    ) {
        let next = match (*mode, *view) {
            // The rear lens sits on the eye ray, so the hit always projects to the center.
            (CameraMode::Player, PlayerView::Rear) => Self::Visible(Vec2::ZERO),
            (CameraMode::Player, PlayerView::Shoulder)
                if let Some(hit) = target.0
                    && let Ok((camera, transform)) = cameras.single()
                    && let Some(ndc) =
                        camera.world_to_ndc(transform, hit.point)
                    && ndc.is_finite()
                    && (0.0..=1.0).contains(&ndc.z) =>
            {
                if world.view().obscures_target(transform.translation(), hit) {
                    Self::Obstructed(ndc.truncate())
                } else {
                    Self::Visible(ndc.truncate())
                }
            }
            _ => Self::Centered,
        };
        projection.set_if_neq(next);
    }
}
