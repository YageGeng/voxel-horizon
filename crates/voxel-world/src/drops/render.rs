//! Shared three-dimensional item meshes for the active content pack, used by dropped stacks
//! and held items alike.
use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::mesh::MeshTag;
use bevy::prelude::*;
use voxel_assets::Items;
use voxel_block::{DisplayTransform, ItemDisplay};
use voxel_inventory::Item;
use voxel_mesh::MeshBuffers;
use voxel_render::{MeshBuffersExt, VoxelMaterial, VoxelMaterials};

use super::DroppedItem;
use super::lighting::ItemLight;

/// The GPU model of one item and the poses it takes in each context.
#[derive(Clone, Debug)]
pub struct ItemVisual {
    /// Poses from the item model's `display`.
    pub display: ItemDisplay,
    mesh: Mesh3d,
    material: MeshMaterial3d<VoxelMaterial>,
}

impl ItemVisual {
    /// Mesh, material and a light sample taken at the entity's own world cell.
    pub fn lit(self) -> impl Bundle {
        (
            self.mesh,
            self.material,
            ItemLight::default(),
            MeshTag::default(),
        )
    }
}

/// Places a model centered on the origin in one display context.
pub trait ItemPose {
    /// The display pose as an entity transform: scale, then rotation, then translation.
    fn pose(self) -> Transform;
}

impl ItemPose for DisplayTransform {
    /// Copies the three components; Bevy applies them in the same order as MC.
    fn pose(self) -> Transform {
        Transform {
            translation: self.translation,
            rotation: self.rotation,
            scale: self.scale,
        }
    }
}

/// Models built so far in this session, keyed by item.
#[derive(Default, Resource)]
pub struct ItemModels(HashMap<Item, ItemVisual>);

/// Builds and caches item models from the loaded pack's registry and terrain materials.
#[derive(SystemParam)]
pub struct ItemRenderer<'w> {
    models: ResMut<'w, ItemModels>,
    items: Res<'w, Items>,
    materials: Res<'w, VoxelMaterials>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

impl ItemRenderer<'_> {
    /// The shared model of `item`, built on first use; `None` for items not in the pack.
    pub fn visual(&mut self, item: Item) -> Option<ItemVisual> {
        if let Some(visual) = self.models.0.get(&item) {
            return Some(visual.clone());
        }
        let Some(def) = self.items.0.get(item) else {
            tracing::debug!("item {:?} is not in the loaded pack", item);
            return None;
        };
        let geometry = MeshBuffers::from(&def.model);
        tracing::debug!(
            "built item model for {} with {} faces",
            def.name,
            geometry.quad_count()
        );
        let visual = ItemVisual {
            display: def.model.display,
            mesh: Mesh3d(
                self.meshes
                    .add(geometry.into_mesh(RenderAssetUsages::RENDER_WORLD)),
            ),
            material: MeshMaterial3d(
                self.materials.for_layer(def.model.layer).clone(),
            ),
        };
        self.models.0.insert(item, visual.clone());
        Some(visual)
    }
}

/// A dropped stack's model pose relative to its physical box.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct GroundPose(pub(crate) Transform);

impl From<DisplayTransform> for GroundPose {
    /// Applies the model's `ground` pose, then lifts or lowers the scaled model so its bottom
    /// rests on the floor of the unit box instead of sinking through it, as MC lifts items.
    fn from(display: DisplayTransform) -> Self {
        let mut pose = display.pose();
        pose.translation.y += 0.5 * (pose.scale.y - 1.);
        Self(pose)
    }
}

impl ItemModels {
    /// Gives each new or replaced drop its shared model, light sample and ground pose. Items
    /// without a model are looked up once, not every frame.
    pub(super) fn attach(
        mut commands: Commands<'_, '_>,
        mut renderer: ItemRenderer<'_>,
        drops: Query<'_, '_, (Entity, &DroppedItem), Added<DroppedItem>>,
    ) {
        for (entity, item) in &drops {
            let Some(visual) = renderer.visual(item.stack.item) else {
                continue;
            };
            let pose = GroundPose::from(visual.display.ground);
            commands.entity(entity).insert((visual.lit(), pose));
        }
    }

    /// Numeric kinds and texture layers belong to the pack that produced them.
    pub(super) fn clear(mut models: ResMut<'_, Self>) {
        models.0.clear();
    }
}
