//! Seeded procedural terrain: heights, biomes, caves, ores and trees.

mod cache;
mod config;
mod error;
mod geography;
mod regional;
mod terrain;

pub use config::{
    GeneratorVersion, OreConfig, Stratum, WorldgenBlocks, WorldgenConfig,
};
pub use error::WorldgenError;
pub use geography::{
    Biome, BiomeColors, BiomePalette, TerrainSurface, WaterBody,
};
pub use terrain::TerrainGenerator;

/// Revision four groups dry biomes into continuous patches without changing elevations.
pub const TERRAIN_REVISION: u32 = 4;

/// Resident terrain entries and total completed builds for diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerrainCacheStats {
    /// Resident entries, including in-flight construction.
    pub entries: usize,
    /// Largest simultaneous resident count.
    pub peak_entries: usize,
    /// Number of published entries over this generator's lifetime.
    pub builds: u64,
}
