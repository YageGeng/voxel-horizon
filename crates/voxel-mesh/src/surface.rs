//! Visible portions of model faces shared by terrain and block-local overlays.

use glam::{IVec3, Vec2, Vec3};
use std::ops::Range;
use typed_builder::TypedBuilder;
use voxel_block::{
    BakedFace, BlockDef, BlockId, BlockRegistry, BlockState, Face,
};

/// Which portion of a baked face survives its neighbors.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FaceSpan {
    /// Preserve authored geometry.
    #[default]
    Full,
    /// The air-exposed surface is lowered.
    Lowered,
    /// Only the strip above a lower neighbor is visible.
    UpperStrip,
    /// A neighbor hides the entire face.
    Hidden,
}

impl FaceSpan {
    /// Converts a shape decision to the vertical interval used for geometry and UV clipping.
    #[must_use]
    pub fn bounds(self, exposed_height: f32) -> Option<Range<f32>> {
        match self {
            Self::Full => Some(0.0..1.0),
            Self::Lowered => Some(0.0..exposed_height),
            Self::UpperStrip => Some(exposed_height..1.0),
            Self::Hidden => None,
        }
    }
}

/// Evaluates culling lazily against either padded terrain data or a live single-cell view.
#[derive(TypedBuilder)]
#[builder(builder_method(vis = ""), builder_type(vis = ""))]
pub struct CellSurface<'a, F> {
    registry: &'a BlockRegistry,
    block: &'a BlockDef,
    kind: u16,
    sample: F,
    top: FaceSpan,
}

impl<'a, F: Fn(IVec3) -> BlockId> CellSurface<'a, F> {
    /// Samples only relative offsets; full-height models never need the cap above them.
    pub fn new(
        registry: &'a BlockRegistry,
        state: &BlockState,
        sample: F,
    ) -> Self {
        let block = registry.block(state.block);
        let top =
            if block.exposed_height < 1.0 && sample(IVec3::Y) == BlockId::AIR {
                FaceSpan::Lowered
            } else {
                FaceSpan::Full
            };
        Self::builder()
            .registry(registry)
            .block(block)
            .kind(state.block)
            .sample(sample)
            .top(top)
            .build()
    }

    /// Resolves both authored cullfaces and height differences between cells of the same kind.
    pub fn span(&self, side: Option<Face>) -> FaceSpan {
        let Some(side) = side else { return self.top };
        let delta = side.normal();
        let neighbor = self.registry.state((self.sample)(delta));
        if neighbor
            .occludes
            .get(side.opposite().index())
            .copied()
            .unwrap_or(false)
        {
            return FaceSpan::Hidden;
        }
        if !self.block.cull_same || neighbor.block != self.kind {
            return self.top;
        }
        // Two adjacent lowered cubes share no visible face except a taller cell's upper strip.
        if self.block.exposed_height < 1.0
            && self.top == FaceSpan::Full
            && !matches!(side, Face::Up | Face::Down)
            && (self.sample)(delta + IVec3::Y) == BlockId::AIR
        {
            FaceSpan::UpperStrip
        } else {
            FaceSpan::Hidden
        }
    }

    /// Returns the actual medium height for translucent volume generation.
    pub fn height(&self) -> f32 {
        if self.top == FaceSpan::Lowered {
            self.block.exposed_height
        } else {
            1.0
        }
    }
}

/// A clipped quad in block-local coordinates with the corresponding authored texture coordinates.
pub struct SurfaceQuad {
    pub corners: [Vec3; 4],
    pub uvs: [Vec2; 4],
}

impl SurfaceQuad {
    /// Clips geometry and texture coordinates together, including rotated and locked textures.
    pub fn clipped(face: &BakedFace, height: Range<f32>) -> Self {
        let mut corners = face.corners;
        let mut uvs = face.uvs;
        if height.start > 0.0 || height.end < 1.0 {
            // Horizontal faces have zero vertical gradient and retain the whole surface texture.
            let [p0, p1, _, p3] = corners;
            let [uv0, uv1, _, uv3] = uvs;
            let uv_per_y =
                (uv1 - uv0) * (p1.y - p0.y) + (uv3 - uv0) * (p3.y - p0.y);
            for (corner, uv) in corners.iter_mut().zip(&mut uvs) {
                let y = height.start + corner.y * (height.end - height.start);
                *uv += uv_per_y * (y - corner.y);
                corner.y = y;
            }
        }
        Self { corners, uvs }
    }

    /// Projects damage onto the dominant local face plane at one texture repeat per block.
    pub fn decal_uvs(&self, normal: Vec3) -> [[f32; 2]; 4] {
        let axis = normal.abs().max_position();
        self.corners.map(|p| match axis {
            0 => [-normal.x.signum() * p.z, 1.0 - p.y],
            1 => [p.x, normal.y.signum() * p.z],
            _ => [normal.z.signum() * p.x, 1.0 - p.y],
        })
    }
}
