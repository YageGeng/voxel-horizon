//! Errors raised while turning content files into a registry.

/// A content error; every variant names the offending block, model or
/// tag id.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RegistryError {
    /// A block or model refers to a model that does not exist.
    #[error("`{referrer}`: model `{model}` not found")]
    MissingModel {
        /// Block or model holding the reference.
        referrer: String,
        /// Missing model id.
        model: String,
    },
    /// A model's `parent` chain loops.
    #[error("model parent cycle: {chain}")]
    ModelCycle {
        /// The chain, `a -> b -> a`.
        chain: String,
    },
    /// A model's `parent` chain is longer than the limit.
    #[error("model `{model}`: parent chain longer than {limit} models", limit = crate::resolve::ModelResolver::MAX_CHAIN)]
    ModelTooDeep {
        /// Model whose chain is too long.
        model: String,
    },
    /// An item model needs elements or a chain ending in `builtin/generated`.
    #[error(
        "item model `{model}` defines no elements and does not derive from builtin/generated"
    )]
    NotGenerated {
        /// Model being resolved.
        model: String,
    },
    /// An item model face asks for a tint or for no shading, which only blocks support.
    #[error("item model `{model}`: face {side:?} uses a tint or shade false")]
    ItemFacePaint {
        /// Item model holding the face.
        model: String,
        /// Side of the offending face.
        side: crate::Face,
    },
    /// A `#variable` is bound nowhere in the model's chain.
    #[error("model `{model}`: texture variable `#{variable}` is not defined")]
    UnresolvedTexture {
        /// Model being resolved.
        model: String,
        /// Unbound variable.
        variable: String,
    },
    /// Texture variables refer to each other in a loop.
    #[error("model `{model}`: texture variable `#{variable}` refers to itself")]
    TextureVariableCycle {
        /// Model being resolved.
        model: String,
        /// First variable seen twice.
        variable: String,
    },
    /// A content id is malformed.
    #[error("`{referrer}`: {source}")]
    InvalidId {
        /// File or id holding the bad reference.
        referrer: String,
        /// What is wrong with the id.
        source: crate::LocationError,
    },
    /// A block or item model face uses a texture that is not in the texture array.
    #[error("`{owner}`: texture `{texture}` not found")]
    MissingTexture {
        /// Block or item model naming the texture.
        owner: String,
        /// Missing texture name.
        texture: String,
    },
    /// No variant matches one of the block's states.
    #[error("block `{block}`: no variant matches state `{state}`")]
    UncoveredState {
        /// Block id.
        block: String,
        /// State written as `name=value,...`.
        state: String,
    },
    /// A `when` clause names an unknown property or value.
    #[error(
        "block `{block}`: unknown value `{value}` for property `{property}`"
    )]
    UnknownPropertyValue {
        /// Block id.
        block: String,
        /// Property name.
        property: String,
        /// Offending value.
        value: String,
    },
    /// Plant ranges are only valid on cutout sprites with a representable final row.
    #[error(
        "block `{block}`: invalid plant model or wind response for `{sprite}`"
    )]
    BadPlant { block: String, sprite: String },
    /// The headless selection catalog and the model ranges must agree.
    #[error(
        "plant {state} references rows {rows:?}, but only {available} shapes exist"
    )]
    MissingPlantRows {
        state: String,
        rows: std::ops::Range<usize>,
        available: usize,
    },
    /// Invalid half-open model coordinates would escape the picking neighborhood.
    #[error("invalid plant bounds {cells:?} at atlas row {row}")]
    BadPlantBounds { row: usize, cells: [u8; 6] },
    /// A rotation is not a multiple of 90 degrees.
    #[error("block `{block}`: rotation {value} is not a multiple of 90")]
    BadRotation {
        /// Block id.
        block: String,
        /// Offending angle.
        value: u16,
    },
    /// A block has a data file but no blockstate file.
    #[error("block `{block}`: no blockstate file")]
    MissingBlockState {
        /// Block id.
        block: String,
    },
    /// A block has a blockstate file but no data file.
    #[error("block `{block}`: no block data file")]
    MissingBlockData {
        /// Block id.
        block: String,
    },
    /// Content uses a feature this version does not support yet.
    #[error("`{block}`: {feature} is not supported yet")]
    UnsupportedFeature {
        /// Block or tag id.
        block: String,
        /// The feature and where it will be supported.
        feature: &'static str,
    },
    /// An element rotation angle other than -45, -22.5, 0, 22.5 or 45.
    #[error(
        "model `{model}`: element rotation {angle} is not one of -45, -22.5, 0, 22.5, 45"
    )]
    BadElementRotation {
        /// Model holding the element.
        model: String,
        /// Offending angle.
        angle: String,
    },
    /// A face in a model declares an invalid UV rotation or tint index.
    #[error("model `{model}`: face {side:?} has invalid {field} {value}")]
    BadFace {
        model: String,
        side: crate::Face,
        field: &'static str,
        value: i32,
    },
    /// Even a whole-tile translation cannot fit this face into the packed UV range.
    #[error(
        "block `{block}`: {side:?} texture coordinates {uv} exceed the packed repeat range"
    )]
    UvRange {
        block: String,
        side: crate::Face,
        uv: String,
    },
    /// A behavior references a missing property, tag or incompatible collision shape.
    #[error("block `{block}`: invalid behavior: {reason}")]
    BadBehavior { block: String, reason: String },
    /// Light must fit the four-bit propagation range.
    #[error("block `{block}`: light_emission {level} must be in 0..=15")]
    BadLightEmission { block: String, level: u8 },
    /// A light color needs a block that emits light, and finite non-negative channels.
    #[error(
        "block `{block}`: light_color needs light_emission and finite, non-negative channels"
    )]
    BadLightColor { block: String },
    /// A lowered surface needs a positive remaining height and a translucent model.
    #[error(
        "block `{block}`: surface_drop {drop} must be in 0..=15 and nonzero values require the translucent render layer"
    )]
    BadSurfaceDrop { block: String, drop: u8 },
    /// A fluid must declare the vanilla `level` property with the values 0 to 15 in order.
    #[error(
        "block `{block}`: a fluid needs a `level` property with the values 0 to 15 in order"
    )]
    BadFluidLevels { block: String },
    /// Water interfaces must use the blended pass.
    #[error(
        "block `{block}`: view_medium water requires the translucent render layer"
    )]
    BadWaterLayer { block: String },
    /// A lowered or water-filled state must provide exactly one outward, cullable quad per unit cube face.
    #[error(
        "block `{block}`: surface_drop or water view_medium requires one complete unit cube with matching cullfaces in every model choice; check model(s) {models}"
    )]
    BadSurfaceModel { block: String, models: String },
    /// A variant value does not parse.
    #[error("block `{block}`: variant `{key}`: {reason}")]
    BadVariant {
        /// Block id.
        block: String,
        /// The variant key as written.
        key: String,
        /// Why the value does not parse.
        reason: String,
    },
    /// A variant key is not `property=value,...`.
    #[error("block `{block}`: malformed variant key `{key}`")]
    BadVariantKey {
        /// Block id.
        block: String,
        /// Offending key.
        key: String,
    },
    /// Block tags refer to each other in a loop.
    #[error("tag cycle: {chain}")]
    TagCycle {
        /// The chain, `a -> b -> a`.
        chain: String,
    },
    /// A tag entry names a block or tag that does not exist.
    #[error("tag `{tag}`: unknown entry `{entry}`")]
    MissingTagEntry {
        /// Tag holding the entry.
        tag: String,
        /// The entry with its namespace filled in, `#` kept for tags.
        entry: String,
    },
    /// The total state count does not fit in a [`crate::BlockId`].
    #[error("too many block states: {count}")]
    TooManyStates {
        /// Total number of states requested.
        count: usize,
    },
    /// More distinct face paints than a packed vertex can index.
    #[error("too many distinct face paints: {count} (limit {max})", max = crate::PaintPalette::MAX)]
    TooManyPaints {
        /// Number of paints requested.
        count: usize,
    },
}

/// A reference cycle written as `a -> b -> a`, for error messages.
pub(crate) struct CycleChain(pub(crate) String);

impl<'a> FromIterator<&'a crate::ResourceLocation> for CycleChain {
    /// Joins the ids in order with ` -> `.
    fn from_iter<I: IntoIterator<Item = &'a crate::ResourceLocation>>(
        ids: I,
    ) -> Self {
        let ids: Vec<String> =
            ids.into_iter().map(ToString::to_string).collect();
        CycleChain(ids.join(" -> "))
    }
}
