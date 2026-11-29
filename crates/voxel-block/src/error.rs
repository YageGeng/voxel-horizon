//! Errors raised while turning content files into a registry.

/// A content error; every variant names the offending block file stem.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RegistryError {
    /// A variant or block refers to a model file that does not exist.
    #[error("block `{block}`: model `{model}` not found")]
    MissingModel {
        /// Block file stem.
        block: String,
        /// Missing model name.
        model: String,
    },
    /// A model texture slot has no entry in the block's `textures`.
    #[error("block `{block}`: texture slot `{slot}` not defined")]
    MissingTextureSlot {
        /// Block file stem.
        block: String,
        /// Missing slot name.
        slot: String,
    },
    /// A texture name has no image in the texture folder.
    #[error("block `{block}`: texture `{texture}` not found")]
    MissingTexture {
        /// Block file stem.
        block: String,
        /// Missing texture name.
        texture: String,
    },
    /// No variant matches one of the block's states.
    #[error("block `{block}`: no variant matches state `{state}`")]
    UncoveredState {
        /// Block file stem.
        block: String,
        /// State written as `name=value,...`.
        state: String,
    },
    /// A `when` clause names an unknown property or value.
    #[error(
        "block `{block}`: unknown value `{value}` for property `{property}`"
    )]
    UnknownPropertyValue {
        /// Block file stem.
        block: String,
        /// Property name.
        property: String,
        /// Offending value.
        value: String,
    },
    /// A rotation is not a multiple of 90 degrees.
    #[error("block `{block}`: rotation {value} is not a multiple of 90")]
    BadRotation {
        /// Block file stem.
        block: String,
        /// Offending angle.
        value: u16,
    },
    /// The block gives both or neither of `model` and `variants`.
    #[error(
        "block `{block}`: exactly one of `model` or `variants` is required"
    )]
    ModelAndVariants {
        /// Block file stem.
        block: String,
    },
    /// The total state count does not fit in a [`crate::BlockId`].
    #[error("too many block states: {count}")]
    TooManyStates {
        /// Total number of states requested.
        count: usize,
    },
}
