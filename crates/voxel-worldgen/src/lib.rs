//! Seeded procedural terrain: heights, biomes, caves, ores and trees.

mod cache;
mod config;
mod error;
mod geography;
mod regional;
mod terrain;

pub use config::{GeneratorVersion, OreConfig, WorldgenBlocks, WorldgenConfig};
pub use error::WorldgenError;
pub use geography::{
    Biome, BiomeColors, BiomePalette, TerrainSurface, WaterBody,
};
pub use terrain::TerrainGenerator;

/// Increment when seeds start yielding different terrain. Saved edits require the original base.
pub const TERRAIN_REVISION: u32 = 2;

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
