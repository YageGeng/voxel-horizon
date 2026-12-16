//! Installation of server-owned terrain into the presentation world.

use bevy::{ecs::entity::EntityHashSet, prelude::*};
use std::sync::Arc;
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::{CellEdit, Chunk, ChunkPos, LocalPos};

use crate::remesh::EditNeighborhood;
use crate::{
    BlockShapesChanged, ChunkCoord, ChunkData, ChunkEntity, ChunkMap,
    ChunkPlanner, ChunkRevision, NeedsMesh,
};

/// The server owns simulation, streaming decisions and persistence for this world.
#[derive(Resource)]
pub struct RemoteWorld;

/// Authoritative feet position used by the normal player and camera spawn path.
#[derive(Resource)]
pub struct RemoteSpawn(pub Vec3);

impl RemoteSpawn {
    /// Count installed layers for the spawn mesh and the closest visible terrain.
    pub fn terrain_percent(&self, chunks: &ChunkMap, view_radius: u8) -> u8 {
        // At a column edge the spawn mesh can be entirely behind the camera.
        // Include the four adjacent meshes unless the server only streams the center.
        let (center, _) = ChunkPos::from_world(self.0.floor().as_ivec3());
        let radius = ChunkPlanner::spawn_radius(view_radius);
        let mut loaded = 0_usize;
        let mut total = 0_usize;
        // The client mirror contains only installed layers, including split packets.
        for key in ChunkPlanner::columns(center, radius) {
            loaded += chunks.0.column_len(key);
            total += voxel_chunk::SkyScan::LAYERS;
        }
        (100 * loaded / total) as u8
    }
}

/// Applies each network message immediately so later messages can use its revision in the same frame.
pub struct RemoteChunks<'a>(pub &'a mut World);

impl RemoteChunks<'_> {
    /// Report actual installs so presentation caches can ignore stale repair snapshots.
    pub fn install_snapshot(
        &mut self,
        pos: ChunkPos,
        rev: ChunkRevision,
        chunk: Arc<Chunk>,
    ) -> bool {
        if !pos.in_world() {
            return false;
        }
        let previous = self.0.resource::<ChunkMap>().0.get(&pos).copied();
        let entity = if let Some(entity) = previous {
            if self
                .0
                .get::<ChunkRevision>(entity)
                .is_some_and(|old| old.0 >= rev.0)
            {
                return false;
            }
            if let Some(old) = self.0.get::<ChunkData>(entity) {
                // The chunk owns the storage-order diff, including sparse cover changes.
                if let Some((dirty, shapes)) =
                    self.mesh_changes(pos, chunk.changes_from(&old.0))
                {
                    self.0.entity_mut(entity).insert((ChunkData(chunk), rev));
                    self.publish(dirty, shapes);
                } else {
                    // Keep any existing readers and the lazily compiled light index.
                    self.0.entity_mut(entity).insert(rev);
                }
                return true;
            }
            // A first installation has no previous cells to compare against.
            self.0.entity_mut(entity).insert((
                ChunkData(chunk),
                rev,
                NeedsMesh,
            ));
            entity
        } else {
            self.0
                .spawn((
                    ChunkEntity,
                    ChunkCoord(pos),
                    Transform::from_translation(pos.origin().as_vec3()),
                    ChunkData(chunk),
                    rev,
                    NeedsMesh,
                ))
                .id()
        };
        self.0.resource_mut::<ChunkMap>().0.insert(pos, entity);
        // Every existing neighbor can now sample a formerly unavailable chunk.
        for (_, neighbor) in pos.neighbors() {
            if let Some(&entity) =
                self.0.resource::<ChunkMap>().0.get(&neighbor)
            {
                self.mark(entity);
            }
        }
        true
    }

    /// Applies an entire validated revision atomically and reports whether the baseline matched.
    pub fn apply_delta(
        &mut self,
        pos: ChunkPos,
        base_rev: ChunkRevision,
        new_rev: ChunkRevision,
        edits: &[(u16, CellEdit)],
    ) -> bool {
        let Some(&entity) = self.0.resource::<ChunkMap>().0.get(&pos) else {
            return false;
        };
        if self.0.get::<ChunkRevision>(entity) != Some(&base_rev)
            || new_rev.0 <= base_rev.0
            || edits.iter().any(|&(i, _)| usize::from(i) >= Chunk::VOLUME)
            // Each revision is published in strictly increasing local order.
            // A second write to a checked host could otherwise replace its water.
            || edits.windows(2).any(|pair| matches!(pair, [a, b] if a.0 >= b.0))
        {
            return false;
        }
        let Some(data) = self.0.get::<ChunkData>(entity) else {
            return false;
        };
        // The bounds and strict ordering above make every host lookup valid
        // against this one baseline, including in a mixed multi-cell revision.
        let cells = edits.iter().map(|&(index, edit)| {
            (
                LocalPos::from_index(usize::from(index))
                    .expect("validated index"),
                edit,
            )
        });
        let blocks = self.0.get_resource::<Blocks>();
        if cells.clone().any(|(local, edit)| {
            let CellEdit::SetOverlay(plant) = edit else {
                return false;
            };
            blocks.is_none_or(|registry| {
                !registry.0.accepts_waterlogged(data.0.get(local), plant)
            }) || data.0.visuals().and_then(|v| v.at(local)).is_some()
        }) {
            return false;
        }

        // Cover changes only touch geometry. Repeated primary writes leave
        // the host and its cover intact, but still advance the revision.
        let changes = cells.clone().filter_map(|(local, edit)| {
            let before = data.0.get(local);
            let after = match edit {
                CellEdit::Set(id) => (id != before).then_some(id)?,
                CellEdit::SetOverlay(_) => before,
                CellEdit::RemoveOverlay => {
                    data.0.visuals()?.at(local)?;
                    before
                },
            };
            Some((local, before, after))
        });
        let Some((dirty, shapes)) = self.mesh_changes(pos, changes) else {
            // A reader may still hold the baseline. Do not detach it for a no-op.
            self.0.entity_mut(entity).insert(new_rev);
            return true;
        };
        // Apply the entire validated revision regardless of presentation demand.
        let mut data = self
            .0
            .get_mut::<ChunkData>(entity)
            .expect("validated baseline");
        let chunk = Arc::make_mut(&mut data.0);
        for (local, edit) in cells {
            chunk.apply_edit(local, edit);
        }
        self.0.entity_mut(entity).insert(new_rev);
        self.publish(dirty, shapes);
        true
    }

    /// Resolve both snapshot differences and deltas against the still-installed terrain.
    fn mesh_changes(
        &self,
        pos: ChunkPos,
        changes: impl Iterator<Item = (LocalPos, BlockId, BlockId)>,
    ) -> Option<(EntityHashSet, BlockShapesChanged)> {
        // Empty revisions advance without detaching a shared baseline or scheduling work.
        let mut changes = changes.peekable();
        changes.peek()?;
        let mut shapes = Vec::new();
        let dirty = EditNeighborhood {
            map: self.0.resource::<ChunkMap>(),
            registry: self
                .0
                .get_resource::<Blocks>()
                .map(|blocks| blocks.0.as_ref()),
            data: |entity| self.0.get::<ChunkData>(entity),
        }
        .affected(changes.map(|(local, before, after)| {
            let change = (pos.origin() + local.as_ivec3(), before, after);
            // Keep the remote notification contract for every primary write.
            // Transparent roofs can change rain height without changing light paths.
            if before != after {
                shapes.push(change);
            }
            change
        }));
        Some((dirty, BlockShapesChanged(shapes)))
    }

    /// Avoid reinserting a marker when adjacent messages arrive in the same frame.
    fn mark(&mut self, entity: Entity) {
        if self.0.get::<NeedsMesh>(entity).is_none() {
            self.0.entity_mut(entity).insert(NeedsMesh);
        }
    }

    /// Observers must see the whole revision, including the new emitter index.
    fn publish(&mut self, dirty: EntityHashSet, shapes: BlockShapesChanged) {
        for entity in dirty {
            self.mark(entity);
        }
        if !shapes.0.is_empty() {
            self.0.trigger(shapes);
        }
    }

    /// Removes departed baselines before their neighbors are considered for meshing.
    pub fn unload(&mut self, coords: &[ChunkPos]) {
        // Remove the entire batch before marking survivors, including diagonal neighbors.
        let mut removed = Vec::with_capacity(coords.len());
        for &pos in coords {
            if let Some(entity) =
                self.0.resource_mut::<ChunkMap>().0.remove(&pos)
            {
                self.0.despawn(entity);
                removed.push(pos);
            }
        }
        let dirty: Vec<_> = self
            .0
            .resource::<ChunkMap>()
            .0
            .affected(removed.into_iter())
            .collect();
        for entity in dirty {
            self.mark(entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wait for the first visible ring, bounded by the server and the world edges.
    #[test]
    fn spawn_progress_respects_the_negotiated_radius() {
        for position in
            [Vec3::new(-0.5, 244., -2.), Vec3::splat(i32::MIN as f32)]
        {
            let spawn = RemoteSpawn(position);
            let center = ChunkPos::from_world(position.floor().as_ivec3()).0;
            let mut chunks = ChunkMap::default();
            for pos in ChunkPlanner::area(center, ChunkPlanner::data_radius(0))
            {
                chunks.0.insert(pos, Entity::PLACEHOLDER);
            }
            assert_eq!(spawn.terrain_percent(&chunks, 0), 100);
            assert!(spawn.terrain_percent(&chunks, 1) < 100);
            for pos in ChunkPlanner::area(center, ChunkPlanner::data_radius(1))
            {
                chunks.0.insert(pos, Entity::PLACEHOLDER);
            }
            assert_eq!(spawn.terrain_percent(&chunks, 16), 100);
            // Even the final missing sky layer must prevent a false 100 percent reading.
            chunks
                .0
                .remove(&ChunkPos(center.0.with_y(ChunkPos::MAX_Y - 1)));
            assert_eq!(spawn.terrain_percent(&chunks, 16), 99);
        }
    }
}
