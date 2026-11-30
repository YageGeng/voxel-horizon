//! Bounded block-light propagation over an immutable meshing snapshot.

use std::collections::VecDeque;

use glam::IVec3;
use voxel_block::{BlockDef, BlockId, BlockRegistry, Face};
use voxel_chunk::{Chunk, ChunkNeighborhood, ChunkPos, LocalPos};

/// Reusable worker storage. Dark terrain never allocates a light volume.
#[derive(Debug, Default)]
pub(crate) struct BlockLight {
    levels: Vec<u8>,
    frontier: VecDeque<(IVec3, u8)>,
}

impl BlockLight {
    // A source reaching a sampled face is at most 14 steps outside the one-cell mesh halo.
    const MARGIN: i32 = BlockDef::MAX_LIGHT as i32 + 1;
    const SIDE: i32 = Chunk::SIZE + 2 * Self::MARGIN;

    /// Rebuilds the maximum contribution from all sources, independently of chunk arrival order.
    #[expect(
        clippy::indexing_slicing,
        reason = "only cells within a positive light radius of the sample box enter the frontier"
    )]
    pub(crate) fn rebuild(
        &mut self,
        hood: &ChunkNeighborhood,
        registry: &BlockRegistry,
    ) -> Option<&Self> {
        self.frontier.clear();
        if registry.max_light_emission() == 0 {
            return None;
        }
        let origin = ChunkPos::default();
        for pos in
            std::iter::once(origin).chain(origin.neighbors().map(|(_, p)| p))
        {
            let Some(chunk) = hood.chunk(pos.0) else {
                continue;
            };
            let origin = pos.origin();
            let mut seed = |local: LocalPos, level| {
                let cell = origin + local.as_ivec3();
                if ChunkPos::mesh_sample_distance(cell) < i32::from(level) {
                    self.frontier.push_back((cell, level));
                }
            };
            if pos.0 != IVec3::ZERO
                && let Some(id) = chunk.uniform()
            {
                let level = registry.emissions().level(id);
                if level == 0 {
                    continue;
                }
                // Buried cells of an opaque neighbor can neither illuminate its exterior
                // nor be sampled by the mesh's one-cell border.
                if registry.state(id).is_full_occluder() {
                    for local in LocalPos::shell() {
                        seed(local, level);
                    }
                    continue;
                }
            }
            chunk.light_sources(registry.emissions()).for_each(seed);
        }
        if self.frontier.is_empty() {
            return None;
        }
        if self.levels.is_empty() {
            self.levels.resize(Self::SIDE.pow(3) as usize, 0);
        } else {
            self.levels.fill(0);
        }
        for &(cell, level) in &self.frontier {
            self.levels[Self::index(cell)] = level;
        }
        // Missing neighbors outside the world are air, as in the geometry snapshot.
        let block_at = |cell| {
            let (pos, local) = ChunkPos::from_world(cell);
            hood.chunk(pos.0)
                .map_or(BlockId::AIR, |chunk| chunk.get(local))
        };
        while let Some((cell, level)) = self.frontier.pop_front() {
            if level <= 1 || self.levels[Self::index(cell)] != level {
                continue;
            }
            let id = block_at(cell);
            let state = registry.state(id);
            let emission = registry.emissions().level(id);
            for face in Face::ALL {
                let next = cell + face.normal();
                // A path that can no longer reach the mesh cannot improve a sample.
                if ChunkPos::mesh_sample_distance(next) >= i32::from(level - 1)
                {
                    continue;
                }
                let slot = &mut self.levels[Self::index(next)];
                if *slot >= level - 1 {
                    continue;
                }
                let transmitted = state.transmitted_light(
                    face,
                    registry.state(block_at(next)),
                    level,
                    emission,
                );
                let next_level = transmitted.saturating_sub(1);
                if *slot < next_level {
                    *slot = next_level;
                    self.frontier.push_back((next, next_level));
                }
            }
        }
        Some(self)
    }

    /// Boundary faces sample the cell outside; inset model faces sample their own cell.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "face samples lie within the one-cell mesh border of the active light volume"
    )]
    pub(crate) fn face_level(
        &self,
        cell: IVec3,
        side: Option<Face>,
        emission: u8,
    ) -> u8 {
        self.levels[Self::index(cell + side.map_or(IVec3::ZERO, Face::normal))]
            .max(emission)
    }

    /// Maps a reachable chunk-relative position, including its lighting halo, to dense storage.
    #[inline]
    fn index(cell: IVec3) -> usize {
        let p = cell + IVec3::splat(Self::MARGIN);
        debug_assert!(p.min_element() >= 0 && p.max_element() < Self::SIDE);
        (p.x + Self::SIDE * (p.z + Self::SIDE * p.y)).cast_unsigned() as usize
    }
}
