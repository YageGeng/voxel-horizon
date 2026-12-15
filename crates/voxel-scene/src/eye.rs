//! Samples the rendered camera eye after interpolation and transform propagation: the medium
//! it is in and the light of its cell, which the water pass and exposure adaptation follow.

use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_block::ViewMedium;
use voxel_chunk::ChunkPos;
use voxel_mesh::LightLevels;
use voxel_render::{CameraEnvironment, ShaderOptions};

use crate::lighting::LightReader;
use voxel_world::{ReadVoxels, StreamingAnchor, VoxelReader};

/// Selects the local view independently of any remote streaming anchors.
/// Meshing and the waterfall spray budget must follow the same eye.
#[derive(SystemParam)]
pub struct RenderAnchor<'w, 's> {
    anchors: Query<
        'w,
        's,
        (&'static GlobalTransform, Option<&'static Camera>),
        With<StreamingAnchor>,
    >,
}

impl RenderAnchor<'_, '_> {
    /// Uses the active camera when it owns an anchor, otherwise a standalone view anchor.
    pub fn eye(&self) -> Option<Vec3> {
        self.anchors
            .iter()
            .find(|(_, camera)| camera.is_some_and(|camera| camera.is_active))
            .or_else(|| self.anchors.iter().next())
            .map(|(transform, _)| transform.translation())
    }

    /// Returns the chunk containing the local eye.
    pub(crate) fn chunk(&self) -> Option<ChunkPos> {
        self.eye()
            .map(|eye| ChunkPos::from_world(eye.floor().as_ivec3()).0)
    }

    /// Checks whether a section belongs to the current view circle.
    pub(crate) fn within(anchor: ChunkPos, pos: ChunkPos, radius: f32) -> bool {
        let dx = pos.0.x.abs_diff(anchor.0.x) as f32;
        let dz = pos.0.z.abs_diff(anchor.0.z) as f32;
        dx * dx + dz * dz <= radius * radius
    }
}

/// Records, for every active world camera, whether its eye is under water, where that
/// water's surface lies, and the sky and block light of the cell around it. Light the
/// world has not computed yet leaves the last reading in place, so exposure never jumps
/// while a chunk's field is pending. The light is only read while the shader options use
/// it: reading it leases the chunk's light field, which costs a re-mesh on every chunk the
/// eye enters.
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
    let reads_light = options.is_some_and(|o| o.reads_eye_light());
    for (entity, camera, transform, mut environment) in &mut cameras {
        if !camera.is_active {
            continue;
        }
        let eye = transform.translation();
        let wet = world.view_medium(eye) == ViewMedium::Water;
        // A few block reads up the column, so edits to it show the same frame.
        if wet
            && let Some(surface) = world.fluid_surface(eye)
            && (environment.water_surface - surface).abs() > f32::EPSILON
        {
            environment.water_surface = surface;
        }
        if environment.underwater != wet {
            environment.underwater = wet;
            tracing::debug!(
                "camera {} {} water at {}",
                entity,
                if wet { "entered" } else { "left" },
                eye
            );
        }
        if reads_light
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
