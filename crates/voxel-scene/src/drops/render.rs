//! Shared three-dimensional item meshes for the active content pack, used by dropped stacks
//! and held items alike.
use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::mesh::MeshTag;
use bevy::prelude::*;
use voxel_assets::{ItemModelId, Items};
use voxel_block::{DisplayTransform, ItemDisplay};
use voxel_inventory::Item;
use voxel_mesh::MeshBuffers;
use voxel_render::{ItemSurface, MeshBuffersExt};

use super::{DropPlayback, lighting::ItemLight};
use voxel_world::DroppedItem;

/// The GPU model of one item and the poses it takes in each context.
#[derive(Clone, Debug)]
pub struct ItemVisual {
    /// Poses from the item model's `display`.
    pub display: ItemDisplay,
    mesh: Mesh3d,
    /// Render layer; the renderer attaches the material the anti-aliasing needs.
    surface: ItemSurface,
}

impl ItemVisual {
    /// Mesh, render layer and a light sample taken at the entity's own world cell.
    pub fn lit(self) -> impl Bundle {
        (
            self.mesh,
            self.surface,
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

/// Models built so far in this session, shared across visually identical items.
#[derive(Default, Resource)]
pub struct ItemModels(HashMap<ItemModelId, ItemVisual>);

/// Builds and caches item models from the loaded pack's registry.
#[derive(SystemParam)]
pub struct ItemRenderer<'w> {
    models: ResMut<'w, ItemModels>,
    items: Res<'w, Items>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

impl ItemRenderer<'_> {
    /// The shared model of `item`, built on first use; `None` for items not in the pack.
    pub fn visual(&mut self, item: Item) -> Option<ItemVisual> {
        let Some(def) = self.items.0.get(item) else {
            tracing::debug!("item {:?} is not in the loaded pack", item);
            return None;
        };
        // A new species with the same geometry and poses reuses the existing GPU mesh.
        if let Some(visual) = self.models.0.get(&def.model_id) {
            return Some(visual.clone());
        }
        let geometry = MeshBuffers::from(def.model.as_ref());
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
            surface: ItemSurface(def.model.layer),
        };
        self.models.0.insert(def.model_id, visual.clone());
        Some(visual)
    }
}

/// A dropped stack's model pose relative to its physical box.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct GroundPose {
    model: Transform,
    /// Smooth the transition to and from idle bobbing without moving the collision box.
    lift: f32,
}

impl From<DisplayTransform> for GroundPose {
    /// Applies the model's `ground` pose, then lifts or lowers the scaled model so its bottom
    /// rests on the floor of the unit box instead of sinking through it, as MC lifts items.
    fn from(display: DisplayTransform) -> Self {
        let mut pose = display.pose();
        pose.translation.y += 0.5 * (pose.scale.y - 1.);
        Self {
            model: pose,
            lift: 0.,
        }
    }
}

impl ItemModels {
    /// Animates the visual box around the interpolated physical center.
    pub(super) fn animate(
        time: Res<'_, Time>,
        fixed: Res<'_, Time<Fixed>>,
        real: Res<'_, Time<Real>>,
        mut drops: Query<
            '_,
            '_,
            (
                &DroppedItem,
                &mut Transform,
                Option<&mut GroundPose>,
                Option<&DropPlayback>,
            ),
        >,
    ) {
        let now = real.elapsed_secs_f64();
        let fraction = fixed.overstep_fraction();
        // Share the spin and bob phase; ease into the bob to avoid a jump at touchdown.
        let rotation = Quat::from_rotation_y(time.elapsed_secs() * 1.8);
        let bob = 0.025 * (1. + (time.elapsed_secs() * 2.4).sin());
        let blend = 1. - (-time.delta_secs() * 20.).exp();
        for (item, mut transform, pose, playback) in &mut drops {
            let (center, resting) = match playback {
                Some(history) => history.sample(now),
                None => (item.interpolated_position(fraction), item.at_rest()),
            };
            let mut body = Transform::from_translation(center)
                .with_rotation(rotation)
                .with_scale(Vec3::splat(DroppedItem::SIZE));
            // Rotate the authored ground offset with the model, never the physical center.
            if let Some(mut pose) = pose {
                let target = if resting { bob } else { 0. };
                pose.lift += (target - pose.lift) * blend;
                body.translation.y += pose.lift;
                body = body * pose.model;
            }
            *transform = body;
        }
    }

    /// Gives each new or replaced drop its shared model, light sample and ground pose. Items
    /// without a model are looked up once, not every frame.
    pub(super) fn attach(
        mut commands: Commands<'_, '_>,
        mut renderer: ItemRenderer<'_>,
        drops: Query<'_, '_, (Entity, &DroppedItem), Added<DroppedItem>>,
    ) {
        for (entity, item) in &drops {
            let Some(visual) = renderer.visual(item.stack().item) else {
                continue;
            };
            let pose = GroundPose::from(visual.display.ground);
            // The headless drop has no visibility component until its model is attached.
            commands.entity(entity).insert((
                visual.lit(),
                pose,
                Visibility::Inherited,
            ));
        }
    }

    /// Numeric kinds and texture layers belong to the pack that produced them.
    pub(super) fn clear(mut models: ResMut<'_, Self>) {
        models.0.clear();
    }
}
