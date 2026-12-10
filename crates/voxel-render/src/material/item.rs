//! The material each item model draws with: the shared voxel material of its render layer.

use bevy::prelude::*;
use voxel_block::Layer;

use super::VoxelMaterials;

/// The render layer of an item model, which takes the voxel material of that layer as it
/// spawns.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
pub struct ItemSurface(pub Layer);

impl ItemSurface {
    /// Gives a new item its material as it spawns, so its first frame draws.
    pub(crate) fn on_add(
        add: On<'_, '_, Add<Self>>,
        surfaces: Query<'_, '_, &Self>,
        materials: Option<Res<'_, VoxelMaterials>>,
        mut commands: Commands<'_, '_>,
    ) {
        if let (Ok(surface), Some(materials)) =
            (surfaces.get(add.entity), materials)
        {
            commands
                .entity(add.entity)
                .insert(MeshMaterial3d(materials.for_layer(surface.0).clone()));
        }
    }
}
