//! `assets/<ns>/textures/**/*.json`: a texture assembled from other textures at load time.

use serde::Deserialize;
use typed_builder::TypedBuilder;

use crate::ResourceLocation;

/// Layers drawn in order onto a transparent square the size of the block texture array.
///
/// Packs can ship third-party sources unmodified and still use their overlays and atlas regions.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeTextureFile {
    /// Back to front.
    pub layers: Vec<CompositeLayer>,
}

/// One source region, optionally flipped and tinted, composited over the layers before it.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct CompositeLayer {
    /// Source texture id, which need not be a block texture.
    pub texture: ResourceLocation,
    /// `[x, y, width, height]` in source pixels; the whole source when absent.
    #[serde(default)]
    #[builder(default, setter(strip_option))]
    pub region: Option<[u32; 4]>,
    /// Top-left destination pixel.
    #[serde(default)]
    #[builder(default)]
    pub at: [u32; 2],
    /// Reverses the region's rows, as entity atlases store some faces upside down.
    #[serde(default)]
    #[builder(default)]
    pub flip_y: bool,
    /// sRGB multiplier for the region's color.
    #[serde(default)]
    #[builder(default, setter(strip_option))]
    pub tint: Option<[u8; 3]>,
}
