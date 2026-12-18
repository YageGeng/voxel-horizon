//! Public interface for the regional terrain generator.
use crate::{
    Biome, TerrainCacheStats, TerrainSurface, WaterBody, WorldgenConfig,
    WorldgenError, regional,
};
use std::sync::Arc;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::BiomeTile;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

/// Seeded terrain and its per-world caches, shared by all chunk workers.
pub struct TerrainGenerator(regional::Terrain);

impl TerrainGenerator {
    /// Resolve the palette once without sampling the world.
    pub fn new(
        config: WorldgenConfig,
        registry: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        regional::Terrain::new(config, registry).map(Self)
    }

    /// Report the immutable rules and effective seed.
    pub fn config(&self) -> &WorldgenConfig {
        &self.0.config
    }

    /// Check the world's bound natural ground materials without sampling terrain or edits.
    #[must_use]
    pub fn is_natural_ground(&self, state: BlockId) -> bool {
        self.0.is_natural_ground(state)
    }

    /// Sample wildlife channels without touching a terrain cache or advancing a generator.
    pub fn animal_sample(&self, home: [i32; 2], channel: u64) -> u64 {
        regional::field::hash(
            self.config().seed,
            glam::IVec2::from_array(home).as_i64vec2(),
            channel,
        )
    }

    /// Produce one vertical slice in the representable world.
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        if !pos.in_world() {
            return Chunk::Uniform(voxel_block::BlockId::AIR);
        }
        self.0.generate(pos)
    }

    /// Only custom palettes with connective roles need a final border candidate scan.
    pub fn generate_with_connections(
        &self,
        pos: ChunkPos,
    ) -> (Chunk, Vec<LocalPos>) {
        let chunk = self.generate(pos);
        let mut cells = Vec::new();
        if !self.0.connecting.is_empty() {
            chunk.for_each_matching(
                |id| self.0.connecting.contains(&id),
                |pos, _| cells.push(pos),
            );
        }
        (chunk, cells)
    }

    /// Sample terrain and the overlying water at a block coordinate.
    pub fn surface_at(&self, x: i32, z: i32) -> TerrainSurface {
        self.0.surface(x, z).terrain
    }

    /// Survey the ruin candidate in the 64×64 cell containing this world position.
    /// Returns `None` for packs without ruins. The result includes the complete site even
    /// when it straddles chunks, and does not request chunks or inspect player edits.
    #[must_use]
    pub fn survey_ruin(&self, x: i32, z: i32) -> Option<crate::RuinSurvey> {
        self.0.survey_ruin(glam::IVec2::new(x, z))
    }

    /// Read the ground excluding water and vegetation.
    pub fn surface_height(&self, x: i32, z: i32) -> i32 {
        self.surface_at(x, z).ground
    }

    /// Return the water type and inclusive top cell.
    pub fn water_at(&self, x: i32, z: i32) -> Option<(WaterBody, i32)> {
        self.surface_at(x, z).water
    }

    /// Return the inclusive span occupied by surface water.
    pub fn water_column(
        &self,
        x: i32,
        z: i32,
    ) -> Option<(WaterBody, std::ops::RangeInclusive<i32>)> {
        let s = self.surface_at(x, z);
        s.water.map(|(body, level)| (body, s.ground + 1..=level))
    }

    /// Resolve local climate and vegetation class.
    pub fn biome(&self, x: i32, z: i32) -> Biome {
        self.0.surface(x, z).biome
    }

    /// Read relief and habitat together, avoiding a second regional lookup during spawn surveys.
    #[must_use]
    pub fn habitat_at(&self, x: i32, z: i32) -> (TerrainSurface, Biome) {
        let sample = self.0.surface(x, z);
        (sample.terrain, sample.biome)
    }

    /// Sample a 256-block skyline tile at the requested resolution without
    /// filling the near-field chunk cache. Out-of-world origins have no tile.
    #[must_use]
    pub fn sample_horizon(
        &self,
        key: glam::IVec2,
        resolution: crate::DistantResolution,
    ) -> Option<crate::DistantTile> {
        self.0.distant_tile(key, resolution)
    }

    /// Return the compiled, repeating band sequence indexed by signed world height.
    #[must_use]
    pub fn strata(&self) -> &[voxel_block::BlockId] {
        self.0.strata()
    }

    /// Read an already sampled stack without starting work on a presentation or simulation thread.
    pub fn resident_tile(&self, key: (i32, i32)) -> Option<Arc<BiomeTile>> {
        self.0.resident_tile(key)
    }

    /// Generate metadata for an edited stack on a worker, sharing its cached terrain solve.
    pub fn biome_tile(&self, pos: ChunkPos) -> Option<Arc<BiomeTile>> {
        // Reject invalid indices before converting the chunk origin back to signed block space.
        pos.in_world().then(|| self.0.biome_tile(pos))
    }

    /// Count completed simulations and current cache residency.
    pub fn erosion_cache_stats(&self) -> TerrainCacheStats {
        self.0.stats()
    }
}
