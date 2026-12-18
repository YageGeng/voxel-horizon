//! Seeded heights, biomes, caves, ores, trees and dismantlable ruins.

mod cache;
mod config;
mod error;
mod geography;
mod regional;
mod terrain;

// Expose the rock and window rules without exposing the compiled registry or regional caches.
pub use config::{
    GeneratorVersion, GeologyConfig, IndicatorConfig, OreConfig, OreWindow,
    Rock, RuinKind, RuinLayouts, ShapeKind, Stratum, TreeBlocks, WindowKey,
    WorldgenBlocks, WorldgenConfig,
};
pub use error::WorldgenError;
pub use geography::{
    Biome, BiomeColors, BiomePalette, TerrainSurface, WaterBody,
};
// A distant slope needs the two absolute cuts but no regional sampler or vein state.
pub use regional::horizon::{
    Canopy, DistantPoint, DistantResolution, DistantRock, DistantTile,
    DistantTree,
};
// Expose world-space results without publishing regional caches or mutable placement rules.
pub use regional::ruins::{RuinRejection, RuinSite, RuinSurvey};
pub use terrain::TerrainGenerator;

/// Identifies the seeded terrain layout used to check saved worlds for compatibility.
/// Bump when the same seed and rules can produce different natural cells.
/// Revision 13 ships regional strata, ore veins, nuggets and loose rocks together.
/// Revision 12 saves need their original generator even though the save schema is unchanged.
pub const TERRAIN_REVISION: u32 = 13;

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
