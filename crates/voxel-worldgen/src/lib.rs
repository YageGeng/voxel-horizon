//! Seeded heights, biomes, caves, ores, trees and dismantlable ruins.

mod cache;
mod config;
mod error;
mod geography;
mod regional;
mod terrain;

pub use config::{
    GeneratorVersion, OreConfig, RuinKind, RuinLayouts, Stratum, TreeBlocks,
    WorldgenBlocks, WorldgenConfig,
};
pub use error::WorldgenError;
pub use geography::{
    Biome, BiomeColors, BiomePalette, TerrainSurface, WaterBody,
};
pub use regional::horizon::{
    Canopy, DistantPoint, DistantResolution, DistantTile, DistantTree,
};
// Expose world-space results without publishing regional caches or mutable placement rules.
pub use regional::ruins::{RuinRejection, RuinSite, RuinSurvey};
pub use terrain::TerrainGenerator;

/// Identifies the seeded terrain layout used to check saved worlds for compatibility.
/// Bump when the same seed and rules can produce different natural cells.
/// The expanded ruins, collapsed walls and buried courses ship together in revision 12.
/// Keep revision 11 saves with their original generator and unchanged schema.
pub const TERRAIN_REVISION: u32 = 12;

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
