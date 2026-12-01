//! Validates drop displacement against the complete prospective edit before changing the world.
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_chunk::ChunkPos;
use voxel_physics::{SolidQuery, VoxelCollider};

use super::{BlockChanges, EditError, WorldView};
use crate::DroppedItem;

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
                self.view.registry.state(change.after).collision.as_slice()
            },
        )
    }

    /// Drop clearance only uses solid boxes.
    fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
        self.collision_boxes(cell)
    }
}

impl EditedTerrain<'_, '_> {
    /// Plans all wakes and escapes atomically, including bodies supported by a changed neighbor.
    pub(super) fn displacements(
        &self,
        drops: &Query<'_, '_, (Entity, &mut DroppedItem)>,
    ) -> Result<Vec<(Entity, Vec3)>, EditError> {
        let mut moves = Vec::new();
        if drops.is_empty() || self.changes.is_empty() {
            return Ok(moves);
        }
        let collider = VoxelCollider::new(self);
        for (id, item) in drops.iter() {
            let contact = item.contact_bounds();
            for cell in contact.collision_cells() {
                let Some(change) = self.changes.get(&cell) else {
                    continue;
                };
                let before = &self.view.registry.state(change.before).collision;
                let after = &self.view.registry.state(change.after).collision;
                if before != after
                    && before.iter().chain(after).any(|b| {
                        contact.intersects(&b.translated(cell.as_vec3()))
                    })
                {
                    let offset = collider.separation(item.bounds()).ok_or_else(|| {
                        tracing::debug!("block edit at {} would enclose a dropped stack at {}", cell,item.position());
                        EditError::Obstructed(cell)
                    })?;
                    moves.push((id, offset));
                    break;
                }
            }
        }
        Ok(moves)
    }
}
