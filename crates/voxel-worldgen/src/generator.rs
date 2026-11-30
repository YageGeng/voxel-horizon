//! The chunk generator.

use glam::IVec3;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::caves::CaveField;
use crate::ids::WorldgenIds;
use crate::noise::TerrainNoise;
use crate::surface::Column;
use crate::trees::TreePlacer;
use crate::{GeneratorVersion, WorldgenConfig, WorldgenError};

/// Surface type of a column.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Biome {
    /// Grass and trees.
    #[default]
    Plains,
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
        Chunk::Dense(cells)
    }
}

/// Produces reproducible chunks for a fixed generator version, configuration and block registry.
pub struct TerrainGenerator {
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
        Ok(Self { config, ids, noise })
    }

    /// The configuration used to compile this generator.
    #[must_use]
    pub fn config(&self) -> &WorldgenConfig {
        &self.config
    }

    /// Surface block height of column (`x`, `z`).
    #[must_use]
    pub fn surface_height(&self, x: i32, z: i32) -> i32 {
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
        let (fx, fz) = (x as f32, z as f32);
        let t = self.noise.temperature(fx, fz);
        let m = self.noise.humidity(fx, fz);
        if t < -0.3 {
            Biome::Snowy
        } else if t > 0.35 && m < 0.0 {
            Biome::Desert
        } else {
            Biome::Plains
        }
    }

    /// Generates every block of chunk `pos`.
    #[must_use]
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        if !pos.in_world() {
            return Chunk::Uniform(BlockId::AIR);
        }
        match self.config.generator_version {
            GeneratorVersion::V1 => self.generate_v1(pos),
        }
    }

    /// Generates an in-world chunk using the V1 terrain and vegetation rules.
    fn generate_v1(&self, pos: ChunkPos) -> Chunk {
        let origin = pos.origin();
        // Each column shares its height and layers across all 32 cells.
        let columns: [Column; 1024] = std::array::from_fn(|i| {
            let (dx, dz) = ((i % 32) as i32, (i / 32) as i32);
            self.column(origin.x + dx, origin.z + dz, origin.y)
        });
        let top = columns.iter().map(|c| c.height).max().unwrap_or(0);
        let sea = self.ids.sea;
        let mut chunk = if origin.y > top {
            sea.map_or(Chunk::Uniform(BlockId::AIR), |sea| {
                sea.above_terrain(origin.y)
            })
        } else {
            self.fill_terrain(origin, &columns, top)
        };
        // A dry shore can overhang any neighboring air, even in an all-sky
        // chunk. All tree cells are strictly above their dry root and sea level.
        if sea.is_none_or(|sea| origin.y + Chunk::SIZE - 1 > sea.level) {
            TreePlacer { generator: self }.place_into(pos, &mut chunk);
        }
        chunk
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
        let cells = match &chunk {
            Chunk::Uniform(id) if connecting.binary_search(id).is_ok() => {
                let mut all = Vec::with_capacity(Chunk::VOLUME);
                all.extend((0..Chunk::VOLUME).filter_map(LocalPos::from_index));
                all
            }
            Chunk::Uniform(_) => Vec::new(),
            Chunk::Dense(states) => states
                .iter()
                .enumerate()
                .filter(|(_, id)| connecting.binary_search(id).is_ok())
                .filter_map(|(index, _)| LocalPos::from_index(index))
                .collect(),
        };
        (chunk, cells)
    }

    /// Soil profile, caves and ores of the chunk at world `origin`.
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
        Chunk::from_fn(|p| {
            let l = p.as_ivec3();
            let index = usize::try_from(l.x + l.z * Chunk::SIZE).unwrap_or(0);
            let column = columns.get(index).copied().unwrap_or_default();
            let y = origin.y + l.y;
            // The heightmap bounds standing water independently of carved air and ores.
            if y > column.height {
                return self
                    .ids
                    .sea
                    .filter(|sea| y <= sea.level)
                    .map_or(BlockId::AIR, |sea| sea.water);
            }
            let depth = column.height - y;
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
