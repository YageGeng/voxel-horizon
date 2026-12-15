//! Per-state data baked from content files, ready for meshing and physics.

use std::sync::Arc;

use glam::{IVec3, Vec2, Vec3};
use typed_builder::TypedBuilder;

use crate::{Aabb, Face, FacePaint, Layer, TextureRef};

/// A solid plant voxel's original linear RGB and leaf mask. Alpha 255
/// preserves its pigment, intermediate values scale only the affected tissue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlantVoxel {
    pub rgba: [u8; 4],
    pub tint: Option<crate::BiomeTint>,
}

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
    /// Bit `i` draws the edge from corner `i` to its successor in a model-based outline.
    #[builder(default)]
    pub(crate) outline_edges: u8,
    /// Side whose full opaque neighbour hides this face.
    #[builder(default)]
    pub cull: Option<Face>,
    /// Cell boundary on which this quad lies, including models with ambient occlusion disabled.
    #[builder(default)]
    pub boundary: Option<Face>,
    /// Side used for ambient occlusion sampling; set only for
    /// axis-aligned faces lying on the cell boundary.
    #[builder(default)]
    pub ao_face: Option<Face>,
    /// Texture array location.
    pub texture: TextureRef,
    /// Item plant faces contain a single voxel pigment instead of sampling a block layer.
    #[builder(default, setter(strip_option))]
    pub voxel: Option<PlantVoxel>,
    /// Resolved paint shared by every vertex of this face.
    #[builder(default)]
    pub paint: FacePaint,
    /// Merge key; set only for faces covering a whole cell side.
    #[builder(default)]
    pub tile: Option<TileKey>,
}

impl BakedFace {
    /// Texture coordinates at face parameters `p`, `0..=1` from the bottom-left corner towards
    /// the top-right one. Bilinear in the corner UVs, so rotated and mirrored faces map alike.
    #[must_use]
    pub fn uv_at(&self, p: Vec2) -> Vec2 {
        let [bl, br, tr, tl] = self.uvs;
        bl.lerp(br, p.x).lerp(tl.lerp(tr, p.x), p.y)
    }
}

/// A face covering a whole cell side, as the greedy mesher sees it: equal
/// keys on neighbouring cells tile into one quad.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, TypedBuilder)]
pub struct TileKey {
    /// Cell side the face lies on.
    pub side: Face,
    /// 0/1 coordinates (x, y, z) of `corners[0]` in bits 0-2 and of
    /// `corners[1]` in bits 3-5; tells rotations of one texture apart.
    pub orientation: u8,
    /// First texture array layer.
    pub layer: u16,
    /// Merging requires identical surface paint as well as identical UVs.
    #[builder(default)]
    pub paint: FacePaint,
    /// A worker fills in eligible biome neighbours from its padded snapshot.
    #[builder(default)]
    pub neighbors: u8,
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
        TileKey::builder()
            .side(side)
            .orientation(TileKey::pack(c0) | (TileKey::pack(c1) << 3))
            .layer(layer)
            .build()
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

/// A pre-baked model and the exclusive end of its weighted interval.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelChoice {
    pub(crate) end: u32,
    pub(crate) faces: Vec<BakedFace>,
}

/// Choices for one matched rule, shared across all states that use it.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPart {
    pub(crate) index: usize,
    pub(crate) choices: Arc<[ModelChoice]>,
    /// Sides with a tile in any choice, and sides repeated in a single choice.
    pub(crate) tile_sides: (u8, u8),
}

impl ModelPart {
    /// Selects one model using absolute cell coordinates and the rule's declaration index.
    fn faces_at(&self, cell: IVec3) -> &[BakedFace] {
        let choices = &*self.choices;
        if let [only] = choices {
            return &only.faces;
        }
        let Some(total) = choices.last().map(|choice| choice.end) else {
            return &[];
        };
        // Mix signed coordinate bits on distinct axes, then avalanche with the
        // SplitMix64 finalizer. This is stable across platforms and chunk rebuilds.
        let [x, y, z] = cell.to_array().map(|v| u64::from(v.cast_unsigned()));
        let mut hash = x.wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ y.wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ z.wrapping_mul(0x94d0_49bb_1331_11eb)
            ^ (self.index as u64).wrapping_mul(0xd6e8_feb8_6659_fd93);
        hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let ticket = (hash ^ (hash >> 31)) % u64::from(total);
        let index =
            choices.partition_point(|choice| u64::from(choice.end) <= ticket);
        choices.get(index).map_or(&[], |choice| &choice.faces)
    }
}

/// Fixed geometry is contiguous; weighted geometry retains one choice group per rule.
/// The public builder carries this type in its inferred return type. The private
/// state module keeps the representation behind the coordinate-aware visitor.
#[derive(Clone, Debug, PartialEq)]
pub enum StateModel {
    Fixed(Vec<BakedFace>),
    Weighted(Vec<ModelPart>),
}

impl StateModel {
    /// Air and unmatched multipart states have an empty fixed model.
    pub(crate) const EMPTY: Self = Self::Fixed(Vec::new());

    /// Flattens fixed parts once at bake time and preserves rule order for weighted draws.
    pub(crate) fn from_parts<'a>(
        parts: impl Iterator<Item = &'a ModelPart> + Clone,
    ) -> Self {
        if parts.clone().any(|part| part.choices.len() > 1) {
            return Self::Weighted(parts.cloned().collect());
        }
        let faces = parts
            .flat_map(|part| part.choices.iter())
            .flat_map(|choice| choice.faces.iter().cloned())
            .collect();
        Self::Fixed(faces)
    }
}

/// Everything the engine needs to know about one block state.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct BlockState {
    /// Index of the owning block in the registry.
    pub block: u16,
    /// Terrain instances share one model atlas. Handheld items retain their own faces.
    #[builder(default)]
    pub plant: Option<crate::PlantModel>,
    /// Select frost variants for the plant growing directly above this state.
    #[builder(default)]
    pub snow_cover: bool,
    /// The builder accepts fixed faces; traversal resolves this model at an absolute cell.
    #[builder(default = StateModel::EMPTY, setter(transform = |faces: Vec<BakedFace>| StateModel::Fixed(faces)))]
    pub(crate) faces: StateModel,
    /// Sides that must emit all quads separately to preserve coincident parts.
    #[builder(default, setter(skip))]
    pub(crate) overlapping_tiles: u8,
    /// Per [`Face::index`]: whether this state fully hides the neighbour
    /// face touching that side.
    #[builder(default)]
    pub occludes: [bool; 6],
    /// Opaque rectangles on partially covered boundaries, in the same tangential axes on opposite sides.
    #[builder(default, setter(skip))]
    pub(crate) partial_sides: Option<Arc<crate::coverage::PartialSides>>,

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
    /// Level of a fluid state; fluids render and flow by it instead of their model.
    #[builder(default)]
    pub fluid: Option<crate::FluidLevel>,
}

impl BlockState {
    /// Visits the contiguous faces of each selected part in declaration order.
    /// Fixed states take one direct call with their baked slice.
    #[inline]
    pub fn for_each_face_group<'a>(
        &'a self,
        cell: IVec3,
        mut draw: impl FnMut(&'a [BakedFace]),
    ) {
        match &self.faces {
            StateModel::Fixed(faces) => draw(faces),
            StateModel::Weighted(parts) => {
                for part in parts {
                    draw(part.faces_at(cell));
                }
            },
        }
    }

    /// Draws the selected model's unique edges in cell units; only models whose picking boxes
    /// subdivide their elements bake any. Returns false when the caller should draw the
    /// ordinary selection boxes. Padding expands each local axis.
    pub fn for_each_model_outline_edge(
        &self,
        cell: IVec3,
        padding: f32,
        mut draw: impl FnMut(Vec3, Vec3),
    ) -> bool {
        let mut drew_edge = false;
        self.for_each_face_group(cell, |faces| {
            for face in faces.iter().filter(|face| face.outline_edges != 0) {
                drew_edge = true;
                let [a, b, c, d] = face.corners;
                let right = (b - a).normalize_or_zero() * padding;
                let up = (d - a).normalize_or_zero() * padding;
                let forward = face.normal * padding;
                let corners = [
                    a - right - up,
                    b + right - up,
                    c + right + up,
                    d - right + up,
                ]
                .map(|p| p + forward);
                for (i, (start, end)) in corners
                    .iter()
                    .zip(corners.iter().cycle().skip(1))
                    .enumerate()
                {
                    if face.outline_edges & (1 << i) != 0 {
                        draw(*start, *end);
                    }
                }
            }
        });
        drew_edge
    }

    /// Returns the merge key when no other selected face could occupy the same mask cell.
    #[must_use]
    #[inline]
    pub fn merge_tile(&self, face: &BakedFace) -> Option<TileKey> {
        face.tile.filter(|tile| {
            self.overlapping_tiles & (1 << tile.side.index()) == 0
        })
    }

    /// Whether a change between these states can alter a light path across one of their boundaries.
    #[must_use]
    pub fn same_light_shape(&self, other: &Self) -> bool {
        self.occludes == other.occludes
            && match (&self.partial_sides, &other.partial_sides) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                (None, None) => true,
                _ => false,
            }
    }

    /// Level that can cross a shared boundary, before the one-cell distance attenuation.
    #[must_use]
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "each face indexes a six-sided array"
    )]
    pub fn transmitted_light(
        &self,
        side: Face,
        neighbor: &Self,
        level: u8,
        emission: u8,
    ) -> u8 {
        let opposite = side.opposite().index();
        if neighbor.occludes[opposite] {
            return 0;
        }
        // Local emission can leave the emitter's shell; light received from elsewhere cannot.
        if level <= emission {
            return level;
        }
        if self.occludes[side.index()] {
            return emission;
        }
        if let (Some(left), Some(right)) =
            (&self.partial_sides, &neighbor.partial_sides)
            && left.seals(side, right)
        {
            return emission;
        }
        level
    }

    /// Whether the state hides neighbours on all six sides; used for
    /// ambient occlusion and whole-chunk culling.
    #[must_use]
    #[inline]
    pub fn is_full_occluder(&self) -> bool {
        self.occludes.iter().all(|o| *o)
    }

    /// Whether one collision box covers `support`'s part of the cell's `face`, so that a
    /// block hanging on that face holds, like vanilla `isFaceSturdy`: a full block's top
    /// is sturdy for both, a fence post's only at its center, a bottom slab's for neither.
    #[must_use]
    pub fn is_face_sturdy(&self, face: Face, support: SupportType) -> bool {
        const EDGE: f32 = 1e-4;
        let (lo, hi) = match support {
            SupportType::Full => (0., 1.),
            SupportType::Center => (7. / 16., 9. / 16.),
        };
        // The covered patch: flat at the face's plane, `lo..hi` along the other two axes.
        let normal = face.normal();
        let plane = normal.max(IVec3::ZERO).as_vec3();
        let across = Vec3::ONE - normal.abs().as_vec3();
        let (min, max) = (plane + across * lo, plane + across * hi);
        self.collision.iter().any(|b| {
            b.min.cmple(min + EDGE).all() && b.max.cmpge(max - EDGE).all()
        })
    }
}

/// How much of a face must be sturdy to hold a block, like vanilla `SupportType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportType {
    /// The whole face, like the wall behind a wall torch or the ground under a plant.
    Full,
    /// The middle 2/16 square, like the top of a post under a standing torch.
    Center,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state that collides with `boxes`, given in 1/16 of a block.
    fn shaped(boxes: &[([f32; 3], [f32; 3])]) -> BlockState {
        BlockState::builder()
            .block(1)
            .collision(
                boxes
                    .iter()
                    .map(|&(min, max)| Aabb {
                        min: Vec3::from(min) / 16.,
                        max: Vec3::from(max) / 16.,
                    })
                    .collect(),
            )
            .build()
    }

    /// Like vanilla `isFaceSturdy`: a full block holds on every face, a fence post only at
    /// the middle of its top, a bottom slab nowhere on top, and nothing without collision.
    #[test]
    fn faces_are_sturdy_like_vanilla_support_types() {
        let full = shaped(&[([0.; 3], [16.; 3])]);
        let post = shaped(&[([6., 0., 6.], [10., 24., 10.])]);
        let slab = shaped(&[([0.; 3], [16., 8., 16.])]);
        let sturdy = |state: &BlockState, face| {
            [SupportType::Full, SupportType::Center]
                .map(|support| state.is_face_sturdy(face, support))
        };
        for face in Face::ALL {
            assert_eq!(sturdy(&full, face), [true, true], "{face:?}");
        }
        assert_eq!(sturdy(&post, Face::Up), [false, true]);
        assert_eq!(sturdy(&post, Face::North), [false, false]);
        assert_eq!(sturdy(&slab, Face::Up), [false, false]);
        assert_eq!(sturdy(&slab, Face::Down), [true, true]);
        assert_eq!(sturdy(&slab, Face::East), [false, false]);
        assert_eq!(sturdy(&shaped(&[]), Face::Up), [false, false]);
    }
}
