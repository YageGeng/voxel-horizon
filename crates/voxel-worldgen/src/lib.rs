//! Seeded procedural terrain: heights, biomes, caves, ores and trees.

mod cache;
mod config;
mod error;
mod geography;
mod regional;
mod terrain;

pub use config::{
    GeneratorVersion, OreConfig, Stratum, TreeBlocks, WorldgenBlocks,
    WorldgenConfig,
};
pub use error::WorldgenError;
pub use geography::{
    Biome, BiomeColors, BiomePalette, TerrainSurface, WaterBody,
};
pub use regional::horizon::{
    Canopy, DistantPoint, DistantResolution, DistantTile, DistantTree,
};
pub use terrain::TerrainGenerator;

/// Identifies the seeded terrain layout used to check saved worlds for compatibility.
/// Bump when the same seed and rules can produce different natural cells.
/// Revision 10 still emits natural-axis logs and sparse aquatic covers. Their
/// new drops and protocol 18 cover writes affect edits only, preserving format 5 saves.
pub const TERRAIN_REVISION: u32 = 10;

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
