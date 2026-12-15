//! Installation of server-owned terrain into the presentation world.

use bevy::prelude::*;
use std::{collections::HashSet, sync::Arc};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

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
    /// Installs an authoritative baseline and invalidates neighboring meshes that sample it.
    pub fn install_snapshot(
        &mut self,
        pos: ChunkPos,
        rev: ChunkRevision,
        chunk: Arc<Chunk>,
    ) {
        if !pos.in_world() {
            return;
        }
        let previous = self.0.resource::<ChunkMap>().0.get(&pos).copied();
        let entity = if let Some(entity) = previous {
            if self
                .0
                .get::<ChunkRevision>(entity)
                .is_some_and(|old| old.0 >= rev.0)
            {
                return;
            }
            // Replacing an existing baseline can change sky columns just like individual edits.
            let changes = self
                .0
                .get::<ChunkData>(entity)
                .map(|old| {
                    (0..Chunk::VOLUME)
                        .filter_map(LocalPos::from_index)
                        .filter_map(|p| {
                            let (before, after) = (old.0.get(p), chunk.get(p));
                            (before != after).then(|| {
                                (pos.origin() + p.as_ivec3(), before, after)
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            self.0.entity_mut(entity).insert((
                ChunkData(chunk),
                rev,
                NeedsMesh,
            ));
            if !changes.is_empty() {
                self.0.trigger(BlockShapesChanged(changes));
            }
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
        self.mark(pos.neighbors().map(|(_, neighbor)| neighbor));
    }

    /// Applies an entire validated revision atomically and reports whether the baseline matched.
    pub fn apply_delta(
        &mut self,
        pos: ChunkPos,
        base_rev: ChunkRevision,
        new_rev: ChunkRevision,
        edits: &[(u16, voxel_chunk::CellEdit)],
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
        // Validate overlay hosts against the current baseline before mutating any
        // slot. A malformed revision must leave the whole shared snapshot intact.
        if edits.iter().any(|&(i, edit)| {
            let voxel_chunk::CellEdit::SetOverlay(plant) = edit else {
                return false;
            };
            let Some(registry) = self.0.get_resource::<voxel_assets::Blocks>()
            else {
                return true;
            };
            let Some(data) = self.0.get::<ChunkData>(entity) else {
                return true;
            };
            let Some(local) = LocalPos::from_index(usize::from(i)) else {
                return true;
            };
            let host = data.0.get(local);
            !registry.0.accepts_waterlogged(host, plant)
                || data.0.visuals().and_then(|v| v.at(local)).is_some()
        }) {
            return false;
        }
        let Some(mut data) = self.0.get_mut::<ChunkData>(entity) else {
            return false;
        };
        let chunk = Arc::make_mut(&mut data.0);
        let mut neighbors = HashSet::new();
        let mut changes = Vec::new();
        for &(i, edit) in edits {
            if let Some(local) = LocalPos::from_index(usize::from(i)) {
                // Overlay edits only invalidate meshes, never the underlying voxel shape.
                let before = chunk.apply_edit(local, edit);
                if let voxel_chunk::CellEdit::Set(after) = edit
                    && before != after
                {
                    changes.push((
                        pos.origin() + local.as_ivec3(),
                        before,
                        after,
                    ));
                }
                neighbors.extend(
                    local
                        .border_offsets()
                        .map(|offset| ChunkPos(pos.0 + offset)),
                );
            }
        }
        self.0.entity_mut(entity).insert((new_rev, NeedsMesh));
        self.mark(neighbors);
        if !changes.is_empty() {
            self.0.trigger(BlockShapesChanged(changes));
        }
        true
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
            if self.0.get::<NeedsMesh>(entity).is_none() {
                self.0.entity_mut(entity).insert(NeedsMesh);
            }
        }
    }

    /// Invalidates only installed entities, including edge and corner sampling neighbors.
    fn mark(&mut self, positions: impl IntoIterator<Item = ChunkPos>) {
        for pos in positions {
            // Neighboring snapshots frequently arrive within the same frame.
            if let Some(&entity) = self.0.resource::<ChunkMap>().0.get(&pos)
                && self.0.get::<NeedsMesh>(entity).is_none()
            {
                self.0.entity_mut(entity).insert(NeedsMesh);
            }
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
