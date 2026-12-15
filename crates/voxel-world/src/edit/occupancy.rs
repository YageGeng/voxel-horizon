//! Validate displacement against the resulting primary shapes. Cover edits leave those intact.
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_chunk::ChunkPos;
use voxel_inventory::ItemStack;
use voxel_physics::{SolidQuery, VoxelCollider};

use super::{BlockChanges, EditError, WorldView};
use crate::{
    DroppedItem,
    drops::{DropBin, DropIndex, MergeSlot},
};

pub(super) struct EditedTerrain<'a, 's> {
    pub view: WorldView<'a, 's>,
    pub changes: &'a BlockChanges,
}

impl SolidQuery for EditedTerrain<'_, '_> {
    /// Resolves staged shapes first and treats unloaded terrain and world bounds as closed.
    fn collision_boxes(&self, cell: IVec3) -> &[Aabb] {
        if !ChunkPos::from_world(cell).0.in_world() {
            return &[Aabb::FULL];
        }
        self.changes.get(&cell).map_or_else(
            || self.view.collision_boxes(cell),
            |change| {
                self.view
                    .registry
                    .state(change.after())
                    .collision
                    .as_slice()
            },
        )
    }

    /// Drop clearance only uses solid boxes.
    fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
        self.collision_boxes(cell)
    }
}

impl EditedTerrain<'_, '_> {
    /// Finds a safe launch point for each removed block of `storage`, such as a chest,
    /// before transferring any items.
    pub(super) fn spills<T>(
        &self,
        storage: Option<&crate::BlockEntities<T>>,
    ) -> Result<Vec<(IVec3, Vec3)>, EditError>
    where
        T: AsRef<[Option<ItemStack>]> + Default + Send + Sync + 'static,
    {
        let mut spills = Vec::new();
        let Some(storage) = storage else {
            return Ok(spills);
        };
        let collider = VoxelCollider::new(self);
        for (&cell, change) in self.changes {
            if self.view.registry.same_block(change.before, change.after()) {
                continue;
            }
            let Some(slots) = storage.at(cell) else {
                continue;
            };
            let center = cell.as_vec3() + Vec3::splat(0.5);
            // All stacks have identical bounds; unopened or empty storage needs no clearance.
            let position = if slots.as_ref().iter().any(Option::is_some) {
                let Some(offset) =
                    collider.separation(DroppedItem::bounds_at(center))
                else {
                    tracing::debug!(
                        "rejected edit at {} because the stored items would be enclosed",
                        cell
                    );
                    return Err(EditError::Obstructed(cell));
                };
                center + offset
            } else {
                center
            };
            spills.push((cell, position));
        }
        Ok(spills)
    }

    /// Tests only changed shapes touching this stack, including a tall fence below the center.
    fn displacement(
        &self,
        collider: &VoxelCollider<'_, Self>,
        item: &DroppedItem,
    ) -> Result<Option<Vec3>, EditError> {
        let contact = item.contact_bounds();
        for cell in contact.collision_cells() {
            let Some(change) = self.changes.get(&cell) else {
                continue;
            };
            let before = &self.view.registry.state(change.before).collision;
            let after = &self.view.registry.state(change.after()).collision;
            if before != after
                && before.iter().chain(after).any(|shape| {
                    contact.intersects(&shape.translated(cell.as_vec3()))
                })
            {
                return collider.separation(item.bounds()).map(Some).ok_or_else(|| {
                    tracing::debug!("block edit at {} would enclose a dropped stack at {}", cell, item.position());
                    EditError::Obstructed(cell)
                });
            }
        }
        Ok(None)
    }
}

/// Reuses candidate bins and reconciles public component writes once per exclusive editor borrow.
struct EditScratch {
    bins: HashSet<DropBin>,
    synchronized: bool,
}

impl FromWorld for EditScratch {
    /// Standalone VoxelWorld systems also need a populated index before their first write.
    fn from_world(world: &mut World) -> Self {
        world.init_resource::<DropIndex>();
        Self {
            bins: HashSet::default(),
            synchronized: false,
        }
    }
}

/// Resolves pending and active stacks against the same proposed terrain transaction.
#[derive(SystemParam)]
pub(super) struct EditDrops<'w, 's> {
    scratch: Local<'s, EditScratch>,
    pub(super) index: ResMut<'w, DropIndex>,
    active: Query<'w, 's, (Entity, &'static mut DroppedItem)>,
}

impl Drop for EditDrops<'_, '_> {
    /// A later borrow (including a ParamSet reborrow in the same tick) may follow an external write.
    fn drop(&mut self) {
        self.scratch.synchronized = false;
    }
}

impl EditDrops<'_, '_> {
    /// Expands the changed shape bounds by the contact radius to include centers across bin boundaries.
    pub(super) fn displacements(
        &mut self,
        terrain: &EditedTerrain<'_, '_>,
    ) -> Result<Vec<(Entity, Vec3)>, EditError> {
        let mut moves = Vec::new();
        if self.index.is_empty() {
            return Ok(moves);
        }
        let bins = &mut self.scratch.bins;
        bins.clear();
        let margin = Vec3::splat(DroppedItem::CONTACT_RADIUS);
        for (&cell, change) in terrain.changes {
            let before = &terrain.view.registry.state(change.before).collision;
            let after = &terrain.view.registry.state(change.after()).collision;
            if before == after {
                continue;
            }
            let Some(bounds) = before
                .iter()
                .chain(after)
                .copied()
                .reduce(|a, b| a.union(&b))
            else {
                continue;
            };
            let bounds = bounds.translated(cell.as_vec3());
            bins.extend(DropBin::covering(
                bounds.min - margin,
                bounds.max + margin,
            ));
        }
        if bins.is_empty() {
            return Ok(moves);
        }
        if !self.scratch.synchronized {
            let now = self.index.this_run();
            self.index.synchronize(&mut self.active, now);
            self.scratch.synchronized = true;
        }
        let collider = VoxelCollider::new(terrain);
        for &bin in &self.scratch.bins {
            for id in self.index.in_bin(bin) {
                let item = self
                    .active
                    .get(id)
                    .ok()
                    .map(|(_, item)| item)
                    .or_else(|| self.index.pending(id));
                if let Some(item) = item
                    && let Some(offset) =
                        terrain.displacement(&collider, item)?
                {
                    moves.push((id, offset));
                }
            }
        }
        Ok(moves)
    }

    /// Commits an escape or a support wake only after all stacks have passed preflight.
    pub(super) fn wake(
        &mut self,
        id: Entity,
        offset: Vec3,
        commands: &mut Commands<'_, '_>,
    ) {
        if let Ok((_, mut item)) = self.active.get_mut(id) {
            item.wake(offset);
            self.index.track(id, item.position());
            commands.entity(id).remove::<MergeSlot>();
        } else {
            self.index.move_pending(id, offset);
        }
    }
}
