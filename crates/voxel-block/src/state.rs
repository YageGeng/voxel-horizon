//! Per-state data baked from content files, ready for meshing and physics.

use glam::{Vec2, Vec3};
use typed_builder::TypedBuilder;

use crate::{Aabb, Face, Layer, TextureRef};

/// One quad of a block model, already rotated into its final pose.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct BakedFace {
    /// Corners in cell units (`0..=1`), counter-clockwise seen from
    /// outside: bottom-left, bottom-right, top-right, top-left.
    pub corners: [Vec3; 4],
    /// Texture coordinates matching `corners`.
    pub uvs: [Vec2; 4],
    /// Outward unit normal.
    pub normal: Vec3,
    /// Side whose full opaque neighbour hides this face.
    #[builder(default)]
    pub cull: Option<Face>,
    /// Side used for ambient occlusion sampling; set only for
    /// axis-aligned faces lying on the cell boundary.
    #[builder(default)]
    pub ao_face: Option<Face>,
    /// Texture array location.
    pub texture: TextureRef,
}

/// Everything the engine needs to know about one block state.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct BlockState {
    /// Index of the owning block in the registry.
    pub block: u16,
    /// Model faces to draw.
    #[builder(default)]
    pub faces: Vec<BakedFace>,
    /// Per [`Face::index`]: whether this state fully hides the neighbour
    /// face touching that side.
    #[builder(default)]
    pub occludes: [bool; 6],
    /// Collision boxes in cell units.
    #[builder(default)]
    pub collision: Vec<Aabb>,
    /// Ray-target boxes in cell units.
    #[builder(default)]
    pub selection: Vec<Aabb>,
    /// Render layer.
    #[builder(default)]
    pub layer: Layer,
    /// Whether the state collides with bodies.
    #[builder(default)]
    pub solid: bool,
}

impl BlockState {
    /// Whether the state hides neighbours on all six sides; used for
    /// ambient occlusion and whole-chunk culling.
    #[must_use]
    pub fn is_full_occluder(&self) -> bool {
        self.occludes.iter().all(|o| *o)
    }
}
