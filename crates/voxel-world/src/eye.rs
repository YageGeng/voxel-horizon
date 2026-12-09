//! Samples the rendered camera eye after interpolation and transform propagation: the medium
//! it is in and the light of its cell, which the water pass and exposure adaptation follow.

use bevy::prelude::*;
use voxel_block::ViewMedium;
use voxel_mesh::LightLevels;
use voxel_render::{CameraEnvironment, ShaderOptions};

use crate::lighting::LightReader;
use crate::{ReadVoxels, VoxelReader};

impl VoxelReader<'_, '_> {
    /// Records, for every active world camera, whether its eye is under water and the sky and
    /// block light of the cell around it. Light the world has not computed yet leaves the last
    /// reading in place, so exposure never jumps while a chunk's field is pending. The light
    /// is only read while eye adaptation uses it: reading it leases the chunk's light field,
    /// which costs a re-mesh on every chunk the eye enters.
    pub(crate) fn update_eye(
        reader: VoxelReader<'_, '_>,
        mut lights: LightReader<'_, '_>,
        options: Option<Res<'_, ShaderOptions>>,
        mut cameras: Query<
            '_,
            '_,
            (Entity, &Camera, &GlobalTransform, &mut CameraEnvironment),
        >,
    ) {
        let world = reader.view();
        // Exposure only adapts where shader options turn it on; nothing else reads the light.
        let adapting = options.is_some_and(|o| o.post.eye_adaptation);
        for (entity, camera, transform, mut environment) in &mut cameras {
            if !camera.is_active {
                continue;
            }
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
            if adapting
                && let Some(sample) = lights.sample(eye.floor().as_ivec3())
            {
                let light = Vec2::new(
                    f32::from(sample.levels.sky()),
                    f32::from(sample.levels.lamp()),
                ) / f32::from(LightLevels::MAX);
                if environment.eye_light != light {
                    environment.eye_light = light;
                }
            }
        }
    }
}
