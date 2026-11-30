//! Samples the rendered camera eye after interpolation and transform propagation.

use bevy::prelude::*;
use voxel_block::ViewMedium;
use voxel_render::CameraEnvironment;

use crate::{ReadVoxels, VoxelReader};

impl VoxelReader<'_, '_> {
    /// Selects the water pass per active camera without changing its terrain pipeline or air fog.
    pub(crate) fn update_camera_media(
        reader: VoxelReader<'_, '_>,
        mut cameras: Query<
            '_,
            '_,
            (Entity, &Camera, &GlobalTransform, &mut CameraEnvironment),
        >,
    ) {
        let world = reader.view();
        for (entity, camera, transform, mut environment) in &mut cameras {
            if camera.is_active {
                let eye = transform.translation();
                let wet = world.view_medium(eye) == ViewMedium::Water;
                if environment.underwater != wet {
                    environment.underwater = wet;
                    tracing::debug!(
                        "camera {} {} water at {}",
                        entity,
                        if wet { "entered" } else { "left" },
                        eye
                    );
                }
            }
        }
    }
}
