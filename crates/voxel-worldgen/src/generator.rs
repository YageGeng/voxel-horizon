//! The chunk generator.

use glam::IVec3;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::caves::CaveField;
use crate::climate::Climate;
use crate::hydrology::Hydrology;
use crate::ids::WorldgenIds;
use crate::noise::TerrainNoise;
use crate::surface::Column;
use crate::{WorldgenConfig, WorldgenError};

/// Surface type of a column.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Biome {
    /// Grass and trees.
    #[default]
    Plains,
    /// Wooded grassland with continuous forest cover.
    Forest,
    /// Sand.
    Desert,
    /// Snow-covered grass.
    Snowy,
}

/// Resolved still water with its inclusive upper world height.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Sea {
    /// Highest world Y occupied by water in exposed columns.
    pub level: i32,
    /// Registry state placed in the flooded part of a column.
    pub water: BlockId,
    /// Optional gravel mapping for coast generation in this pack.
    pub gravel: Option<BlockId>,
}

impl Sea {
    /// Fills an above-ground chunk with uniform water, air, or a horizontal slab.
    fn above_terrain(self, bottom: i32) -> Chunk {
        if bottom > self.level {
            return Chunk::Uniform(BlockId::AIR);
        }
        if bottom + Chunk::SIZE - 1 <= self.level {
            return Chunk::Uniform(self.water);
        }
        // Dense storage is ordered by height, so all wet layers form one prefix.
        let wet_layers = (self.level - bottom + 1).unsigned_abs() as usize;
        let layer_size = Chunk::VOLUME / Chunk::SIZE as usize;
        let mut cells = Box::new([BlockId::AIR; Chunk::VOLUME]);
        cells
            .split_at_mut(wet_layers * layer_size)
            .0
            .fill(self.water);
        Chunk::from(cells)
    }
}

/// Produces reproducible chunks for a fixed generator version, configuration and block registry.
#[derive(typed_builder::TypedBuilder)]
#[builder(builder_method(vis = "pub(crate)"), builder_type(vis = "pub(crate)"))]
pub struct TerrainGenerator {
    #[builder(default, setter(skip))]
    pub(crate) hydrology: Hydrology,
    pub(crate) config: WorldgenConfig,
    pub(crate) ids: WorldgenIds,
    pub(crate) noise: TerrainNoise,
}

impl TerrainGenerator {
    /// Base height where mountain ridges start to add height.
    const MOUNTAIN_BASE: f32 = 60.0;

    /// Height below which no surface lies.
    const MIN_SURFACE: f32 = -120.0;

    /// Height above which no terrain exists, keeping trees inside the world.
    const MAX_SURFACE: f32 = 249.0;

    /// Maximum density returned by the grassland climate, used to reject cold border roots.
    pub(crate) const MAX_TREE_DENSITY: f32 = 3.0;

    /// Blocks the snow line moves up or down with edge noise.
    const SNOW_LINE_JITTER: i32 = 4;

    /// Compiles all terrain rules against the supplied registry for this world.
    ///
    /// # Errors
    /// Returns the invalid configuration field if noise or block resolution fails.
    pub fn new(
        config: WorldgenConfig,
        registry: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        config.validate_frequencies()?;
        let ids = WorldgenIds::resolve(&config, registry)?;
        let noise = TerrainNoise::new(&config);
        Ok(Self::builder().config(config).ids(ids).noise(noise).build())
    }

    /// The configuration used to compile this generator.
    #[must_use]
    pub fn config(&self) -> &WorldgenConfig {
        &self.config
    }

    /// Uncarved continental terrain, independent of all water and spatial caches.
    #[must_use]
    pub(crate) fn base_height(&self, x: i32, z: i32) -> i32 {
        let (fx, fz) = (x as f32, z as f32);
        let mut h = self.config.spline_height(self.noise.continent(fx, fz));
        if h > TerrainGenerator::MOUNTAIN_BASE {
            h += self.noise.mountain(fx, fz)
                * (h - TerrainGenerator::MOUNTAIN_BASE)
                * 0.8;
        }
        h += self.noise.detail(fx, fz) * 6.0;
        h.clamp(TerrainGenerator::MIN_SURFACE, TerrainGenerator::MAX_SURFACE)
            .round() as i32
    }

    /// Biome of column (`x`, `z`).
    #[must_use]
    pub fn biome(&self, x: i32, z: i32) -> Biome {
        self.vegetation(x, z).0
    }

    /// Grass, foliage and water colors of column (`x`, `z`), blended across biome edges;
    /// `None` when the pack configures no biome colors.
    #[must_use]
    pub fn biome_colors(&self, x: i32, z: i32) -> Option<crate::BiomeColors> {
        let palette = self.config.biome_colors.as_ref()?;
        Some(palette.blend(self.climate(x, z)))
    }

    /// Temperature and humidity of column (`x`, `z`).
    fn climate(&self, x: i32, z: i32) -> Climate {
        let (fx, fz) = (x as f32, z as f32);
        Climate {
            temperature: self.noise.temperature(fx, fz),
            humidity: self.noise.humidity(fx, fz),
        }
    }

    /// Uses one climate sample for the biome and a continuous forest-edge tree density.
    /// Edge noise shifts the climate before the biome thresholds, so biomes interleave
    /// along their edges, while tree density follows the unshifted humidity.
    pub(crate) fn vegetation(&self, x: i32, z: i32) -> (Biome, f32) {
        let climate = self.climate(x, z);
        let biome = climate.jittered(self.noise.edge(x, z)).biome();
        let density = if matches!(biome, Biome::Snowy | Biome::Desert) {
            0.
        } else {
            climate.tree_density()
        };
        (biome, density)
    }

    /// Whether a surface at `height` in column (`x`, `z`) lies above the snow line, which
    /// edge noise moves up to [`Self::SNOW_LINE_JITTER`] blocks either way.
    pub(crate) fn above_snow_line(&self, x: i32, z: i32, height: i32) -> bool {
        // Saturates for extreme lines such as `i32::MAX`, which `unsigned_abs` still handles.
        let margin = height.saturating_sub(self.config.snow_line);
        // Only surfaces near the line pay for the noise sample.
        if margin.unsigned_abs() > Self::SNOW_LINE_JITTER.unsigned_abs() {
            return margin > 0;
        }
        let shift = (self.noise.edge(x, z) * Self::SNOW_LINE_JITTER as f32)
            .round() as i32;
        margin >= shift
    }

    /// Generates every block of chunk `pos`.
    #[must_use]
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        if !pos.in_world() {
            return Chunk::Uniform(BlockId::AIR);
        }
        let origin = pos.origin();
        let tile = self.terrain_tile(pos.0.x, pos.0.z);
        let limits = tile.limits;
        let mut chunk =
            if origin.y > limits.ground_max && origin.y > limits.water_max {
                Chunk::Uniform(BlockId::AIR)
            } else if origin.y > limits.ground_max
                && let Some(sea) = self.ids.sea
                && (limits.water_min == limits.water_max
                    || origin.y + 31 <= limits.water_min)
            {
                Sea {
                    level: limits.water_min,
                    ..sea
                }
                .above_terrain(origin.y)
            } else {
                self.fill_terrain(origin, &tile.columns, limits.ground_max)
            };
        if self.config.tree_chance > 0. {
            self.place_trees(pos, &tile, &mut chunk);
        }
        tile.meadow.place(pos.0.y, &mut chunk);
        chunk.compacted()
    }

    /// Generates a chunk and collects only the cells whose state needs loaded neighbors.
    #[must_use]
    pub fn generate_with_connections(
        &self,
        pos: ChunkPos,
    ) -> (Chunk, Vec<LocalPos>) {
        let chunk = self.generate(pos);
        // Read the final terrain after trees have replaced any underlying states.
        // The built-in palette skips all candidate work.
        let connecting = &self.ids.connecting;
        if connecting.is_empty() {
            return (chunk, Vec::new());
        }
        let mut cells = Vec::new();
        chunk.for_each_matching(
            |id| connecting.binary_search(&id).is_ok(),
            |pos, _| cells.push(pos),
        );
        (chunk, cells)
    }

    /// Soil profile, caves and ores of the chunk at world `origin`, kept full-width so trees
    /// and plants are plain stores until the finished chunk is compacted once.
    fn fill_terrain(
        &self,
        origin: IVec3,
        columns: &[Column; 1024],
        top: i32,
    ) -> Chunk {
        let config = &self.config;
        // Caves are only sampled when some cell lies deep enough.
        // World heights are bounded. Compare actual depth so even i32::MAX is valid protection.
        let caves = (top - origin.y > config.cave_min_depth)
            .then(|| CaveField::sample(&self.noise, origin));
        Chunk::dense_from_fn(|p| {
            let l = p.as_ivec3();
            let index = usize::try_from(l.x + l.z * Chunk::SIZE).unwrap_or(0);
            let column = columns.get(index).copied().unwrap_or_default();
            let y = origin.y + l.y;
            // The heightmap bounds standing water independently of carved air and ores.
            if y > column.land.height {
                return self
                    .ids
                    .sea
                    .filter(|_| {
                        column.land.water.is_some_and(|(_, level)| y <= level)
                    })
                    .map_or(BlockId::AIR, |sea| sea.water);
            }
            if let Some(cave) = column.land.cave {
                let (bed, ceiling) =
                    (i32::from(cave.bed), i32::from(cave.ceiling));
                if y > bed && y < ceiling {
                    return self
                        .ids
                        .sea
                        .filter(|_| {
                            column
                                .land
                                .water
                                .is_some_and(|(_, level)| y <= level)
                        })
                        .map_or(BlockId::AIR, |sea| sea.water);
                }
                // Keep a two-block stone lining where unrelated noise caves intersect the bed or the vault.
                if (bed - 1..=bed).contains(&y)
                    || (ceiling..=ceiling + 1).contains(&y)
                {
                    return self.ids.stone;
                }
            }
            let depth = column.land.height - y;
            if depth > config.cave_min_depth
                && caves
                    .as_ref()
                    .is_some_and(|c| c.is_cave(l, config.cave_threshold))
            {
                return BlockId::AIR;
            }
            if depth == 0 {
                column.top
            } else if depth <= config.dirt_depth {
                column.soil
            } else {
                // Ore replaces the rock stratum even when other strata share its block ID.
                self.ore_at(origin + l).unwrap_or(self.ids.stone)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::TerrainGenerator;
    use fixture::{REFERENCE_SEED, registry, settings};

    /// The integration tests' registry and settings, for crate-private rules.
    mod fixture {
        #![allow(
            dead_code,
            reason = "the shared fixture also serves other tests"
        )]
        use crate as voxel_worldgen;
        include!("../tests/worldgen/common.rs");
    }

    /// The snow line moves at most four blocks with edge noise, both ways along a row, and
    /// lines at the integer limits put every surface on one side without overflowing.
    #[test]
    fn snow_line_jitters_within_four_blocks() {
        let generator = |line: i32| {
            let mut config = settings(REFERENCE_SEED);
            config.snow_line = line;
            TerrainGenerator::new(config, &registry()).expect("generator")
        };
        let g = generator(100);
        let mut sides = [false; 2];
        for x in 0..256 {
            assert!(
                g.above_snow_line(x, 0, 105) && !g.above_snow_line(x, 0, 95)
            );
            sides[usize::from(g.above_snow_line(x, 0, 100))] = true;
        }
        assert_eq!(sides, [true; 2], "the line never moved at its own height");
        for (line, above) in [(i32::MIN, true), (i32::MAX, false)] {
            let g = generator(line);
            for height in [-120, -2, 0, 249] {
                assert_eq!(
                    g.above_snow_line(0, 0, height),
                    above,
                    "{line} at {height}"
                );
            }
        }
    }
}
