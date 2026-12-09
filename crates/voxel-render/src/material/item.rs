//! The material family each item model draws with: the prepass item material under temporal
//! anti-aliasing, which needs the item's own motion, and the terrain material otherwise.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_block::Layer;

use super::{ItemMaterial, ItemMaterials, VoxelMaterial, VoxelMaterials};
use crate::ShaderOptions;

/// The render layer of an item model. The item takes the material family the live
/// anti-aliasing needs: [`ItemMaterials`], which draw into the prepass for their own motion,
/// only under temporal anti-aliasing; the terrain's [`VoxelMaterials`] otherwise, so other
/// presets draw items once like terrain.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
pub struct ItemSurface(pub Layer);

/// What choosing and attaching an item's material reads.
#[derive(SystemParam)]
pub(crate) struct ItemFamilies<'w> {
    options: Option<Res<'w, ShaderOptions>>,
    terrain: Option<Res<'w, VoxelMaterials>>,
    items: Option<Res<'w, ItemMaterials>>,
}

impl ItemFamilies<'_> {
    /// Whether items must draw their own motion: under TAA, or wherever no options rule it
    /// out.
    fn motion(&self) -> bool {
        self.options
            .as_ref()
            .is_none_or(|o| o.post.anti_aliasing.is_temporal())
    }

    /// Gives the item `entity` drawing `surface` the material of the family in use, removing
    /// the other family's.
    fn attach(&self, mut entity: EntityCommands<'_>, surface: ItemSurface) {
        let (Some(terrain), Some(items)) = (&self.terrain, &self.items) else {
            return;
        };
        if self.motion() {
            entity
                .remove::<MeshMaterial3d<VoxelMaterial>>()
                .insert(MeshMaterial3d(items.for_layer(surface.0).clone()));
        } else {
            entity
                .remove::<MeshMaterial3d<ItemMaterial>>()
                .insert(MeshMaterial3d(terrain.for_layer(surface.0).clone()));
        }
    }
}

impl ItemSurface {
    /// Gives a new item its material as it spawns, so its first frame draws.
    pub(crate) fn on_add(
        add: On<'_, '_, Add<Self>>,
        surfaces: Query<'_, '_, &Self>,
        families: ItemFamilies<'_>,
        mut commands: Commands<'_, '_>,
    ) {
        if let Ok(&surface) = surfaces.get(add.entity) {
            families.attach(commands.entity(add.entity), surface);
        }
    }

    /// Moves every item to the family the options now need, when that changed.
    pub(crate) fn follow_options(
        surfaces: Query<
            '_,
            '_,
            (Entity, &Self, Has<MeshMaterial3d<ItemMaterial>>),
        >,
        families: ItemFamilies<'_>,
        mut commands: Commands<'_, '_>,
    ) {
        let motion = families.motion();
        for (entity, &surface, drawn_with_motion) in &surfaces {
            if drawn_with_motion != motion {
                families.attach(commands.entity(entity), surface);
            }
        }
    }
}
