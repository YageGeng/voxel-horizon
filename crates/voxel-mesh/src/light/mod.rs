//! Bounded light propagation over an immutable meshing snapshot.

mod sky;
pub(crate) use sky::{SkyLight, SkyScratch};

use std::collections::VecDeque;

use glam::IVec3;
use voxel_block::{BlockDef, BlockId, BlockRegistry, Face};
use voxel_chunk::{Chunk, ChunkNeighborhood, ChunkPos, LocalPos};

/// Incident voxel light encoded as two 4-bit levels. Zero represents ordinary daylight.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LightLevels(u8);

impl LightLevels {
    /// The brightest sky or block light level.
    pub const MAX: u8 = 15;

    /// Encodes sky deficit and lamp intensity in the same order used by voxel faces.
    #[must_use]
    pub fn new(sky: u8, lamp: u8) -> Self {
        Self(((15 - sky.min(15)) << 4) | lamp.min(15))
    }

    /// Sky light level, 0 to 15.
    #[must_use]
    pub const fn sky(self) -> u8 {
        15 - (self.0 >> 4)
    }

    /// Block light level, 0 to 15.
    #[must_use]
    pub const fn lamp(self) -> u8 {
        self.0 & 15
    }
}

impl From<LightLevels> for u8 {
    /// Returns the packed sky deficit and lamp intensity used by the vertex and water formats.
    fn from(light: LightLevels) -> Self {
        light.0
    }
}

/// Reusable worker storage. Dark terrain never allocates a light volume.
#[derive(Debug, Default)]
pub(crate) struct LightVolume {
    levels: Vec<u8>,
    frontier: VecDeque<(IVec3, u8)>,
}

impl LightVolume {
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
        self.propagate(hood, registry, |id| registry.emissions().level(id));
        Some(self)
    }

    /// Spreads either channel through the same baked boundaries, pruning paths too far from a mesh sample.
    #[expect(
        clippy::indexing_slicing,
        reason = "the distance check bounds each cell inside the light halo"
    )]
    fn propagate(
        &mut self,
        hood: &ChunkNeighborhood,
        registry: &BlockRegistry,
        emission_at: impl Fn(BlockId) -> u8,
    ) {
        while let Some((cell, level)) = self.frontier.pop_front() {
            if level <= 1 || self.levels[Self::index(cell)] != level {
                continue;
            }
            let id = hood.block_at(cell);
            let state = registry.state(id);
            let emission = emission_at(id);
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
                    registry.state(hood.block_at(next)),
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

/// Incident light retained for moving objects in a chunk. Uniform chunks need no voxel array.
#[derive(Debug)]
pub enum CellLights {
    Uniform(LightLevels),
    Grid(Box<[LightLevels]>),
}

impl Default for CellLights {
    /// Full daylight is the standalone mesher's default.
    fn default() -> Self {
        Self::Uniform(LightLevels::default())
    }
}

impl CellLights {
    /// Captures the worker fields before their scratch storage is reused.
    pub(crate) fn capture(
        sky: SkyLight<'_>,
        lamp: Option<&LightVolume>,
    ) -> Self {
        if let SkyLight::Uniform(level) = sky
            && lamp.is_none()
        {
            return Self::Uniform(LightLevels::new(level, 0));
        }
        let mut cells = Vec::with_capacity(Chunk::VOLUME);
        for y in 0..Chunk::SIZE {
            for z in 0..Chunk::SIZE {
                for x in 0..Chunk::SIZE {
                    let p = IVec3::new(x, y, z);
                    cells.push(LightLevels::new(
                        sky.level(p),
                        lamp.map_or(0, |l| l.face_level(p, None, 0)),
                    ));
                }
            }
        }
        if let Some(&first) = cells.first()
            && cells.iter().all(|&v| v == first)
        {
            return Self::Uniform(first);
        }
        Self::Grid(cells.into_boxed_slice())
    }

    /// Reads the same packed levels used on an adjacent terrain face.
    #[must_use]
    pub fn at(&self, local: LocalPos) -> LightLevels {
        match self {
            Self::Uniform(level) => *level,
            Self::Grid(cells) => {
                cells.get(local.index()).copied().unwrap_or_default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accessors return what `new` packed, with inputs above 15 clamped.
    #[test]
    fn level_accessors_invert_new() {
        for sky in 0..16 {
            for lamp in 0..16 {
                let levels = LightLevels::new(sky, lamp);
                assert_eq!((levels.sky(), levels.lamp()), (sky, lamp));
            }
        }
        let bright = LightLevels::new(20, 99);
        assert_eq!((bright.sky(), bright.lamp()), (15, 15));
    }
}
