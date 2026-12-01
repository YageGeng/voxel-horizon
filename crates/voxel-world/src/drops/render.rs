//! Shared three-dimensional block meshes for the active content pack.
use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::Layer;
use voxel_mesh::MeshBuffers;
use voxel_render::{MeshBuffersExt, VoxelMaterial, VoxelMaterials};

use super::DroppedItem;

#[derive(Default, Resource)]
pub(super) struct DropModels(
    HashMap<u16, (Mesh3d, MeshMaterial3d<VoxelMaterial>)>,
);

impl DropModels {
    /// Builds geometry once per encountered kind and reuses terrain textures and material passes.
    pub(super) fn attach(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        materials: Res<'_, VoxelMaterials>,
        mut models: ResMut<'_, Self>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        drops: Query<'_, '_, (Entity, &DroppedItem), Without<Mesh3d>>,
    ) {
        for (entity, item) in &drops {
            let block = item.stack.block;
            let model = models.0.entry(block).or_insert_with(|| {
                let state = blocks.0.item_model(block);
                let geometry = MeshBuffers::from(state);
                tracing::debug!(
                    "built dropped item model for {} with {} faces",
                    blocks.0.block(block).name,
                    geometry.quad_count()
                );
                let mesh = meshes
                    .add(geometry.into_mesh(RenderAssetUsages::RENDER_WORLD));
                let material = if state.layer == Layer::Translucent {
                    &materials.translucent
                } else {
                    &materials.solid
                };
                (Mesh3d(mesh), MeshMaterial3d(material.clone()))
            });
            commands.entity(entity).insert((
                model.clone(),
                super::lighting::ItemLight::default(),
                bevy::mesh::MeshTag::default(),
            ));
        }
    }

    /// Numeric kinds and texture layers belong to the pack that produced them.
    pub(super) fn clear(mut models: ResMut<'_, Self>) {
        models.0.clear();
    }
}
