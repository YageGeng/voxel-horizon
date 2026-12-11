//! Errors reported while compiling a world generator.

use voxel_block::ResourceLocation;

/// A worldgen setting that cannot be used to generate terrain.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorldgenError {
    /// The raw settings could not be decoded.
    #[error("invalid worldgen settings JSON: {details}")]
    InvalidSettings {
        /// The JSON decoder's reason and source position.
        details: String,
    },
    /// A noise field would exceed FastNoiseLite's signed lattice coordinates.
    #[error("worldgen field `{field}`: {details}")]
    InvalidFrequency {
        /// Frequency setting from the content pack.
        field: &'static str,
        /// The supplied value and supported finite range.
        details: String,
    },
    /// A chance lies outside `0..=1`.
    #[error("worldgen field `{field}`: chance {details} is outside 0..=1")]
    InvalidChance {
        /// Chance setting from the content pack.
        field: &'static str,
        /// The supplied value.
        details: String,
    },
    /// `field` names a block that does not exist.
    #[error("worldgen field `{field}`: unknown block `{name}`")]
    UnknownBlock {
        /// Config field, e.g. `sand` or `ores[1]`.
        field: String,
        /// Unknown block id.
        name: ResourceLocation,
    },
    /// Sea level is enabled without a water block.
    #[error(
        "worldgen field `blocks.water` is required when `sea_level` is set"
    )]
    MissingWaterBlock,
}
