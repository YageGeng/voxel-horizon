//! Direct and scattered daylight in the bounded worker volume.

use glam::{IVec2, IVec3};
use voxel_block::{BlockDef, BlockRegistry, Face};
use voxel_chunk::{Chunk, ChunkNeighborhood, ChunkPos, SkyNeighborhood};

use super::LightVolume;

const SIDE: usize = LightVolume::SIDE as usize;

/// Reused row-major direct heights; the volume is materialized only for scattered light.
#[derive(Debug, Default)]
pub(crate) struct SkyScratch {
    heights: Vec<[i16; SIDE]>,
    volume: LightVolume,
}

/// Uniform sky and deep underground meshes do not need a dense light field.
#[derive(Clone, Copy)]
pub(crate) enum SkyLight<'a> {
    Uniform(u8),
    Plane(i32),
    Direct(&'a [[i16; SIDE]]),
    Field(&'a LightVolume),
}

impl SkyLight<'_> {
    /// Samples the light at the same cell used for the face's block light.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "face samples are inside the worker halo"
    )]
    pub(crate) fn level(self, cell: IVec3) -> u8 {
        match self {
            Self::Uniform(level) => level,
            Self::Plane(threshold) => {
                if cell.y >= threshold {
                    BlockDef::MAX_LIGHT
                } else {
                    0
                }
            },
            Self::Direct(heights) => {
                let p = cell + IVec3::splat(LightVolume::MARGIN);
                if cell.y
                    >= i32::from(
                        heights[p.z.cast_unsigned() as usize]
                            [p.x.cast_unsigned() as usize],
                    )
                {
                    BlockDef::MAX_LIGHT
                } else {
                    0
                }
            },
            Self::Field(field) => field.face_level(cell, None, 0),
        }
    }
}

impl SkyScratch {
    /// Seeds only steps from direct daylight into shadow. A vertical direct ray ends at a closed boundary,
    /// so every scattered path starts by crossing a horizontal edge between different column heights.
    #[expect(
        clippy::indexing_slicing,
        reason = "row and column indices are bounded by the worker volume"
    )]
    pub(crate) fn rebuild_sky<'a>(
        &'a mut self,
        hood: &ChunkNeighborhood,
        registry: &BlockRegistry,
        sky: &SkyNeighborhood,
        origin_y: i32,
    ) -> SkyLight<'a> {
        let [lowest, highest] = sky.bounds();
        if highest < origin_y {
            return SkyLight::Uniform(BlockDef::MAX_LIGHT);
        }
        if lowest >= origin_y + Chunk::SIZE + i32::from(BlockDef::MAX_LIGHT) {
            return SkyLight::Uniform(0);
        }
        // A flat threshold has no horizontal transition to seed scattered light.
        if lowest == highest {
            return SkyLight::Plane(lowest - origin_y);
        }
        self.heights.resize(SIDE, [0; SIDE]);
        for (z, row) in self.heights.iter_mut().enumerate() {
            sky.copy_row(
                IVec2::new(
                    -LightVolume::MARGIN,
                    z as i32 - LightVolume::MARGIN,
                ),
                row,
            );
            for h in row {
                *h -= origin_y as i16;
            }
        }
        let heights = &self.heights;
        if heights.iter().flatten().all(|&h| h <= -1) {
            return SkyLight::Uniform(BlockDef::MAX_LIGHT);
        }
        if heights.iter().flatten().all(|&h| {
            i32::from(h) >= Chunk::SIZE + i32::from(BlockDef::MAX_LIGHT)
        }) {
            return SkyLight::Uniform(0);
        }

        self.seed_boundaries(hood, registry);
        let heights = &self.heights;
        let field = &mut self.volume;
        if field.frontier.is_empty() {
            return SkyLight::Direct(heights);
        }
        field.levels.resize(SIDE.pow(3), 0);
        for (y, plane) in field
            .levels
            .as_chunks_mut::<{ SIDE * SIDE }>()
            .0
            .iter_mut()
            .enumerate()
        {
            let y = y as i16 - LightVolume::MARGIN as i16;
            for (row, hs) in
                plane.as_chunks_mut::<SIDE>().0.iter_mut().zip(heights)
            {
                for (level, &height) in row.iter_mut().zip(hs) {
                    *level = if y >= height { BlockDef::MAX_LIGHT } else { 0 };
                }
            }
        }
        // Several daylight faces can feed one shadow cell. Queue it only once.
        field.frontier.retain(|&(cell, level)| {
            let slot = &mut field.levels[LightVolume::index(cell)];
            let unseen = *slot < level;
            *slot = level;
            unseen
        });
        field.propagate(hood, registry, |_| 0);
        SkyLight::Field(field)
    }
    /// Collects horizontal openings where direct light can cross into a shadowed column.
    #[expect(
        clippy::indexing_slicing,
        reason = "all height rows and baked faces have fixed sizes"
    )]
    fn seed_boundaries(
        &mut self,
        hood: &ChunkNeighborhood,
        registry: &BlockRegistry,
    ) {
        let field = &mut self.volume;
        field.frontier.clear();
        for (z, row) in self.heights.iter().enumerate() {
            for (x, &height) in row.iter().enumerate() {
                let cell = IVec3::new(
                    x as i32 - LightVolume::MARGIN,
                    0,
                    z as i32 - LightVolume::MARGIN,
                );
                for (face, other) in [
                    (Face::East, row.get(x + 1)),
                    (Face::South, self.heights.get(z + 1).map(|r| &r[x])),
                ] {
                    let Some(&other) = other else { continue };
                    if height == other {
                        continue;
                    }
                    let (side, source) = if height < other {
                        (face, cell)
                    } else {
                        (face.opposite(), cell + face.normal())
                    };
                    let low =
                        i32::from(height.min(other)).max(-LightVolume::MARGIN);
                    let high = i32::from(height.max(other))
                        .min(LightVolume::SIDE - LightVolume::MARGIN);
                    for y in low..high {
                        let from = source.with_y(y);
                        let to = from + side.normal();
                        let level = BlockDef::MAX_LIGHT - 1;
                        if ChunkPos::mesh_sample_distance(to)
                            >= i32::from(level)
                        {
                            continue;
                        }
                        // Most height steps enter an opaque hill. Its receiving face alone rejects the ray.
                        let into = registry.state(hood.block_at(to));
                        if !into.occludes[side.opposite().index()]
                            && registry
                                .state(hood.block_at(from))
                                .transmitted_light(
                                    side,
                                    into,
                                    BlockDef::MAX_LIGHT,
                                    0,
                                )
                                > 0
                        {
                            field.frontier.push_back((to, level));
                        }
                    }
                }
            }
        }
    }
}
