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
    /// Merge key; set only for faces covering a whole cell side.
    #[builder(default)]
    pub tile: Option<TileKey>,
}

/// A face covering a whole cell side, as the greedy mesher sees it: equal
/// keys on neighbouring cells tile into one quad.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TileKey {
    /// Cell side the face lies on.
    pub side: Face,
    /// 0/1 coordinates (x, y, z) of `corners[0]` in bits 0-2 and of
    /// `corners[1]` in bits 3-5; tells rotations of one texture apart.
    pub orientation: u8,
    /// First texture array layer.
    pub layer: u16,
}

impl TileKey {
    /// UVs of every full face, matching corners bottom-left, bottom-right,
    /// top-right, top-left.
    pub const UVS: [Vec2; 4] = [
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 0.0),
    ];

    /// Key of a full face on `side` with unit-cell `corners`.
    #[must_use]
    pub fn new(side: Face, corners: &[Vec3; 4], layer: u16) -> TileKey {
        let [c0, c1, _, _] = *corners;
        TileKey {
            side,
            orientation: TileKey::pack(c0) | (TileKey::pack(c1) << 3),
            layer,
        }
    }

    /// Unit-cell corners: bottom-left, bottom-right, top-right, top-left.
    #[must_use]
    pub fn corners(self) -> [Vec3; 4] {
        let c0 = TileKey::unpack(self.orientation);
        let c1 = TileKey::unpack(self.orientation >> 3);
        // Corners run counter-clockwise seen from outside, so "up" along
        // the face is the normal crossed with "right".
        let up = self.side.normal().as_vec3().cross(c1 - c0);
        [c0, c1, c1 + up, c0 + up]
    }

    /// Packs a unit-cell corner's 0/1 coordinates into three bits.
    fn pack(corner: Vec3) -> u8 {
        u8::from(corner.x > 0.5)
            | (u8::from(corner.y > 0.5) << 1)
            | (u8::from(corner.z > 0.5) << 2)
    }

    /// Unpacks three bits into a unit-cell corner.
    fn unpack(bits: u8) -> Vec3 {
        let bit = |i: u8| f32::from((bits >> i) & 1);
        Vec3::new(bit(0), bit(1), bit(2))
    }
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
