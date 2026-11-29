//! On-disk content formats (RON) for blocks, models and animations.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::face::Face;

/// Parsing with the RON options every content format uses.
///
/// `implicit_some` lets files write `model: "cube"` instead of
/// `model: Some("cube")`. Implemented for every deserializable type, so
/// any format reads as `BlockFile::from_ron(src)`.
pub trait FromRon: DeserializeOwned {
    /// Parses `src`.
    ///
    /// # Errors
    /// Returns the RON error with its line and column.
    fn from_ron(src: &str) -> Result<Self, ron::error::SpannedError> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(src)
    }
}

impl<T: DeserializeOwned> FromRon for T {}

/// Render layer of a block.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq)]
pub enum Layer {
    /// Fully opaque; can hide neighbouring faces.
    #[default]
    Opaque,
    /// Alpha-tested (leaves, plants).
    Cutout,
    /// Alpha-blended (water, glass).
    Translucent,
}

/// A `*.block.ron` file; the block name is the file stem.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockFile {
    /// Property name to allowed values; the first value is the default.
    #[serde(default)]
    pub properties: BTreeMap<String, Vec<String>>,
    /// Ordered state-to-model rules; the first match wins.
    #[serde(default)]
    pub variants: Vec<VariantFile>,
    /// Model for blocks without variants.
    #[serde(default)]
    pub model: Option<String>,
    /// Model texture slot to texture name.
    pub textures: BTreeMap<String, String>,
    /// Whether the block collides with bodies.
    pub solid: bool,
    /// Whether rays (block targeting) stop at the block; off for fluids.
    #[serde(default = "selectable_default")]
    pub selectable: bool,
    /// Render layer.
    pub layer: Layer,
    /// Hide faces between two blocks of this kind.
    #[serde(default)]
    pub cull_same: bool,
}

/// Blocks are targetable unless a file says otherwise.
const fn selectable_default() -> bool {
    true
}

/// One rule mapping a partial property assignment to a model.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariantFile {
    /// Properties that must match; omitted ones match anything.
    #[serde(default)]
    pub when: BTreeMap<String, String>,
    /// Model name.
    pub model: String,
    /// Rotation about X in degrees, applied first.
    #[serde(default)]
    pub rotate_x: u16,
    /// Rotation about Y in degrees, applied second.
    #[serde(default)]
    pub rotate_y: u16,
}

/// A `*.model.ron` file; the model name is the file stem.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    /// Geometry of the model.
    pub shape: Shape,
}

/// Model geometry.
#[derive(Clone, Debug, Deserialize)]
pub enum Shape {
    /// A box in 0..=16 cell units with per-face textures.
    Cuboid {
        /// Minimum corner.
        from: [u8; 3],
        /// Maximum corner.
        to: [u8; 3],
        /// Faces to draw; missing faces are not drawn.
        faces: BTreeMap<Face, FaceFile>,
    },
    /// Two crossed diagonal quads (plants).
    Cross {
        /// Texture slot name.
        texture: String,
    },
}

/// One drawn face of a cuboid.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceFile {
    /// Texture slot name.
    pub texture: String,
    /// Whether a full opaque neighbour on this side hides the face.
    pub cull: bool,
}

/// A `*.anim.ron` file next to an animated texture strip.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimFile {
    /// Seconds per frame.
    pub frame_time: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face::Face;

    #[test]
    fn parses_block_file_with_variants() {
        let src = r#"(properties: {"axis": ["y","x","z"]},
          variants: [(when: {"axis": "x"}, model: "column",
                      rotate_x: 90, rotate_y: 90)],
          textures: {"end": "trunk_top", "side": "trunk_side"},
          solid: true, layer: Opaque)"#;
        let f: BlockFile = BlockFile::from_ron(src).unwrap();
        assert_eq!(f.variants[0].rotate_y, 90);
        assert_eq!(f.properties["axis"], ["y", "x", "z"]);
        assert!(!f.cull_same);
        assert!(f.model.is_none());
    }

    #[test]
    fn parses_cross_and_cuboid_models() {
        let cross: ModelFile =
            ModelFile::from_ron(r#"(shape: Cross(texture: "plant"))"#).unwrap();
        assert!(
            matches!(cross.shape, Shape::Cross { ref texture } if texture == "plant")
        );
        let slab: ModelFile = ModelFile::from_ron(
            r#"(shape: Cuboid(from: (0, 0, 0), to: (16, 8, 16),
                faces: { Up: (texture: "top", cull: false) }))"#,
        )
        .unwrap();
        let Shape::Cuboid { to, faces, .. } = slab.shape else {
            panic!("expected cuboid");
        };
        assert_eq!(to, [16, 8, 16]);
        assert!(!faces[&Face::Up].cull);
    }

    #[test]
    fn rejects_unknown_fields() {
        let src = r#"(textures: {}, solid: true, layer: Opaque, colour: 1)"#;
        let parsed = BlockFile::from_ron(src);
        assert!(parsed.is_err_and(|e| e.to_string().contains("colour")));
    }

    #[test]
    fn parses_anim_file() {
        let a: AnimFile = AnimFile::from_ron("(frame_time: 0.15)").unwrap();
        assert!((a.frame_time - 0.15).abs() < 1e-6);
    }
}
