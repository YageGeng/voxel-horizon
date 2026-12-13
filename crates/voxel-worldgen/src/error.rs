//! Errors reported while compiling a world generator.

/// A worldgen setting that cannot be used to generate terrain.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorldgenError {
    /// The raw settings could not be decoded.
    #[error("invalid worldgen settings: {details}")]
    InvalidSettings {
        /// The JSON decoder's reason and source position.
        details: String,
    },
    /// A noise frequency lies outside the supported sampling range.
    #[error("worldgen field `{field}`: {details}")]
    InvalidFrequency {
        /// Frequency setting from the content pack.
        field: &'static str,
        /// The supplied value and supported finite range.
        details: String,
    },
    /// Sea level is enabled without a water block.
    #[error(
        "worldgen field `blocks.water` is required when `sea_level` is set"
    )]
    MissingWaterBlock,
}
