//! Mesh invalidation shared by local transactions and authoritative terrain updates.

use bevy::{ecs::entity::EntityHashSet, prelude::*};
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{ChunkPos, LocalPos};

use crate::{ChunkData, ChunkMap};

/// Borrow the pre-edit terrain through either a system query or an exclusive world.
pub(crate) struct EditNeighborhood<'a, F> {
    pub map: &'a ChunkMap,
    pub registry: Option<&'a BlockRegistry>,
    pub data: F,
}

impl<'a, F: Fn(Entity) -> Option<&'a ChunkData>> EditNeighborhood<'a, F> {
    /// Include every changed cell, even a cover-only edit with an unchanged host.
    pub(crate) fn affected(
        &self,
        edits: impl IntoIterator<Item = (IVec3, BlockId, BlockId)>,
    ) -> EntityHashSet {
        let mut dirty = EntityHashSet::default();
        for (cell, before, after) in edits {
            let (pos, local) = ChunkPos::from_world(cell);
            dirty.extend(self.map.0.get(&pos).copied());
            let range = self.light_range(pos, local, before, after);
            // A positive range already covers every touching face, edge and corner
            // because the mesh halo reaches one cell beyond the receiver's geometry.
            if range == 0 {
                dirty.extend(local.border_offsets().filter_map(|offset| {
                    self.map.0.get(&ChunkPos(pos.0 + offset)).copied()
                }));
            } else {
                dirty.extend(pos.neighbors().filter_map(
                    |(offset, neighbor)| {
                        let relative =
                            local.as_ivec3() - ChunkPos(offset).origin();
                        (ChunkPos::mesh_sample_distance(relative)
                            < i32::from(range))
                        .then(|| self.map.0.get(&neighbor).copied())
                        .flatten()
                    },
                ));
            }
        }
        dirty
    }

    /// Bound changed block light from emission and paths opened or closed by a wall.
    fn light_range(
        &self,
        pos: ChunkPos,
        local: LocalPos,
        before: BlockId,
        after: BlockId,
    ) -> u8 {
        // Covers leave the primary state intact. Replicas without a content pack
        // can still track geometry and revisions without resolving light sources.
        let Some(registry) = self.registry.filter(|_| before != after) else {
            return 0;
        };
        let old = registry.emissions().level(before);
        let new = registry.emissions().level(after);
        let mut range = if old == new { 0 } else { old.max(new) };
        let max = registry.max_light_emission();
        if range == max
            || registry
                .state(before)
                .same_light_shape(registry.state(after))
        {
            return range;
        }
        // A new source already covers every path through another edited cell.
        // Only pre-existing emitters need a lookup for paths opened or closed by a wall.
        for (offset, candidate) in
            std::iter::once((IVec3::ZERO, pos)).chain(pos.neighbors())
        {
            // Chunk-relative coordinates avoid overflow at the horizontal world limits.
            let relative = local.as_ivec3() - ChunkPos(offset).origin();
            if ChunkPos::mesh_sample_distance(relative)
                >= i32::from(max - range)
            {
                continue;
            }
            if let Some(data) =
                self.map.0.get(&candidate).and_then(|&e| (self.data)(e))
            {
                range = range.max(
                    data.0
                        .light_sources(registry.emissions())
                        .level_at(relative),
                );
                if range == max {
                    break;
                }
            }
        }
        range
    }
}
