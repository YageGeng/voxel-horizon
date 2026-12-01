//! Shared water bounds for attenuating blended fragments at their own world position.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::storage::{ShaderBuffer, ShaderBufferData};

use super::{WaterRegion, tree::WaterTree};
use crate::CameraEnvironment;

/// Material binding shared by all voxel meshes and the per-view transparent pass.
#[derive(Clone, ExtractResource, Resource)]
#[extract_app(bevy::render::RenderApp)]
pub(crate) struct WaterScene(pub(crate) Handle<ShaderBuffer>);

impl WaterScene {
    /// Reserves the aligned header and one zero-initialized node for an empty GPU binding.
    pub(crate) fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        let mut buffer = ShaderBuffer::with_size(64, RenderAssetUsages::all());
        buffer.label = "voxel water bounds".into();
        Self(buffers.add(buffer))
    }

    /// Rebuilds at most once per frame, coalescing edits made while every camera was dry.
    pub(super) fn update(
        scene: Res<'_, Self>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
        regions: Query<'_, '_, Ref<'_, WaterRegion>>,
        mut removed: RemovedComponents<'_, '_, WaterRegion>,
        cameras: Query<'_, '_, (&Camera, &CameraEnvironment)>,
        mut dirty: Local<'_, bool>,
    ) {
        *dirty = *dirty
            || scene.is_changed()
            || !removed.is_empty()
            || regions.iter().any(|region| region.is_changed());
        removed.clear();
        if !*dirty
            || !cameras
                .iter()
                .any(|(camera, env)| camera.is_active && env.underwater)
        {
            return;
        }
        let Some(mut buffer) = buffers.get_mut(&scene.0) else {
            tracing::error!(
                "cannot update missing water bounds buffer {:?}",
                scene.0.id()
            );
            return;
        };
        let capacity = buffer.buffer_size();
        let mut boxes = Vec::new();
        for region in &regions {
            boxes.extend_from_slice(&region.0);
        }
        let tree = WaterTree::from(boxes);
        buffer.clear();
        // The shader reads the live node count; stale capacity from a denser scene is harmless.
        buffer.extend_from_slice(&[
            0,
            tree.nodes.len() as u32,
            tree.uniform_light,
            0,
        ]);
        buffer.extend_from_slice(&tree.nodes);
        if let ShaderBufferData::Initialized { buffer_size, .. } =
            &mut buffer.data
        {
            *buffer_size = capacity.max((*buffer_size).next_power_of_two());
        }
        *dirty = false;
    }
}
