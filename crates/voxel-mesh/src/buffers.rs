//! Vertex buffers produced by the mesher, in Bevy attribute layout.

use std::ops::Range;

use glam::{Vec2, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{BakedFace, FacePaint, TileKey, ViewMedium};

/// One render layer's vertices; four vertices and six indices per quad.
#[derive(Clone, Debug, Default, PartialEq, TypedBuilder)]
pub struct MeshBuffers {
    /// Chunk-local positions.
    #[builder(default)]
    pub positions: Vec<[f32; 3]>,
    /// Unit normals.
    #[builder(default)]
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates inside one array layer.
    #[builder(default)]
    pub uv0: Vec<[f32; 2]>,
    /// Texture layer and signed (32 × sky deficit + 2 × block light + AO brightness). The sign marks water.
    /// Light is constant across a quad, so interpolating this attribute interpolates only AO.
    #[builder(default)]
    pub uv1: Vec<[f32; 2]>,
    /// Optional sRGB tint and shade flag. Plain chunks omit this vertex stream.
    #[builder(default)]
    pub colors: Vec<[u8; 4]>,
    /// Triangle list.
    #[builder(default)]
    pub indices: Vec<u32>,
    /// Chunk-local centre per quad; filled only for translucent buffers.
    #[builder(default)]
    pub quad_centers: Vec<Vec3>,
}

impl MeshBuffers {
    /// Vertex brightness for AO levels 0 (darkest) to 3 (open).
    pub const AO_BRIGHTNESS: [f32; 4] = [0.45, 0.6, 0.8, 1.0];

    /// Empty buffers with room for `quads` quads.
    #[must_use]
    pub fn with_quad_capacity(quads: usize) -> Self {
        Self::builder()
            .positions(Vec::with_capacity(quads * 4))
            .normals(Vec::with_capacity(quads * 4))
            .uv0(Vec::with_capacity(quads * 4))
            .uv1(Vec::with_capacity(quads * 4))
            .indices(Vec::with_capacity(quads * 6))
            .build()
    }

    /// Whether there is nothing to draw.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Number of quads.
    #[must_use]
    pub fn quad_count(&self) -> usize {
        self.positions.len() / 4
    }

    /// Tests whether the published quads can be drawn from this eye without rewriting any indices.
    #[must_use]
    pub fn is_back_to_front(&self, eye: Vec3) -> bool {
        self.quad_centers.len().checked_mul(6) == Some(self.indices.len())
            && self
                .quad_centers
                .iter()
                .map(|c| c.distance_squared(eye))
                .is_sorted_by(|a, b| a.total_cmp(b).is_ge())
    }

    /// Reorders quad centers and their original triangle pairs in place, leaving vertex attributes alone.
    #[expect(
        clippy::indexing_slicing,
        reason = "the sorted source slots form a permutation of both equally sized slices"
    )]
    pub fn sort_back_to_front(&mut self, eye: Vec3) {
        // Only paired centers and complete triangle groups describe sortable quads.
        let count = self.quad_centers.len().min(self.indices.len() / 6);
        self.quad_centers.truncate(count);
        self.indices.truncate(6 * count);
        if self.is_back_to_front(eye) {
            return;
        }
        // Cache each distance once. Original slots break ties without shuffling coplanar faces.
        let mut order: Vec<_> = self
            .quad_centers
            .iter()
            .enumerate()
            .map(|(slot, c)| (c.distance_squared(eye), slot))
            .collect();
        order.sort_unstable_by(|(a, i), (b, j)| b.total_cmp(a).then(i.cmp(j)));
        let groups = self.indices.as_chunks_mut::<6>().0;
        let centers = &mut self.quad_centers;
        for start in 0..count {
            if order[start].1 == start {
                continue;
            }
            // Fill each hole from its source, saving only the first quad until the cycle closes.
            let saved = (groups[start], centers[start]);
            let mut dst = start;
            loop {
                let src = std::mem::replace(&mut order[dst].1, dst);
                if src == start {
                    (groups[dst], centers[dst]) = saved;
                    break;
                }
                groups[dst] = groups[src];
                centers[dst] = centers[src];
                dst = src;
            }
        }
    }

    /// Appends one face placed at `origin` with packed per-corner light and AO.
    pub(crate) fn push_face(
        &mut self,
        origin: Vec3,
        face: &BakedFace,
        shades: [u16; 4],
    ) {
        self.push_quad(
            face.corners.map(|c| origin + c),
            face.uvs,
            face.normal,
            (face.texture.base_layer, face.paint, ViewMedium::Air),
            shades,
        );
    }

    /// Emits a translucent cube's visible height interval and records its actual sorting centre.
    pub(crate) fn push_translucent_face(
        &mut self,
        origin: Vec3,
        face: &BakedFace,
        shades: [u16; 4],
        height: Range<f32>,
        medium: ViewMedium,
    ) {
        let mut corners = face.corners;
        let mut uvs = face.uvs;
        if height.start > 0.0 || height.end < 1.0 {
            // The vertical texture gradient follows the authored orientation, including rotated UVs.
            // On horizontal faces both edge heights are zero, preserving the entire surface texture.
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
        self.quad_centers
            .push(origin + corners.iter().copied().sum::<Vec3>() / 4.0);
        self.push_quad(
            corners.map(|corner| origin + corner),
            uvs,
            face.normal,
            (face.texture.base_layer, face.paint, medium),
            shades,
        );
    }

    /// Appends one merged quad: `tile`'s unit corners scaled by `extent`
    /// (1 on the normal axis) and placed at `origin`, with uniform packed
    /// light and AO. UVs grow with the extent so the texture tiles once per
    /// cell, keeping the face's own orientation.
    pub(crate) fn push_tile(
        &mut self,
        origin: Vec3,
        tile: TileKey,
        extent: Vec3,
        shade: u16,
    ) {
        let corners = tile.corners();
        let [c0, c1, _, c3] = corners;
        // uv.x runs along corner 0 -> 1, uv.y along corner 3 -> 0.
        let scale =
            Vec2::new(extent.dot((c1 - c0).abs()), extent.dot((c3 - c0).abs()));
        self.push_quad(
            corners.map(|c| origin + c * extent),
            TileKey::UVS.map(|uv| uv * scale),
            tile.side.normal().as_vec3(),
            (tile.layer, tile.paint, ViewMedium::Air),
            [shade; 4],
        );
    }

    /// Writes four vertices and six indices of one quad with chunk-local
    /// `corners` and packed per-corner light and AO.
    fn push_quad(
        &mut self,
        corners: [Vec3; 4],
        uvs: [Vec2; 4],
        normal: Vec3,
        (layer, paint, medium): (u16, FacePaint, ViewMedium),
        shades: [u16; 4],
    ) {
        let base = u32::try_from(self.positions.len()).unwrap_or(u32::MAX);
        // Plain chunks keep the original vertex stride. Backfill preceding quads
        // only when the first painted or unshaded face actually appears.
        if !self.colors.is_empty() || paint != FacePaint::default() {
            self.colors.resize(self.positions.len(), [255; 4]);
            self.colors.extend([paint.vertex(); 4]);
        }
        let layer = f32::from(layer);
        let ao_sign = if medium == ViewMedium::Water {
            -1.0
        } else {
            1.0
        };
        for ((corner, uv), level) in corners.iter().zip(uvs).zip(shades) {
            let b = 2.0 * f32::from(level >> 2)
                + Self::AO_BRIGHTNESS
                    .get(usize::from(level & 3))
                    .copied()
                    .unwrap_or(1.0);
            self.positions.push(corner.to_array());
            self.normals.push(normal.to_array());
            self.uv0.push(uv.to_array());
            self.uv1.push([layer, ao_sign * b]);
        }
        let [a0, a1, a2, a3] = shades;
        // Split along the brighter diagonal to avoid AO streaks.
        let quad = if a0 + a2 < a1 + a3 {
            [0, 1, 3, 1, 2, 3]
        } else {
            [0, 1, 2, 0, 2, 3]
        };
        self.indices.extend(quad.map(|i| base + i));
    }
}

impl From<&voxel_block::BlockState> for MeshBuffers {
    /// Builds an isolated model centered on its block, with authored UVs, tint and open faces.
    fn from(state: &voxel_block::BlockState) -> Self {
        let mut mesh = Self::default();
        state.for_each_face_group(glam::IVec3::ZERO, |group| {
            for face in group {
                mesh.push_face(Vec3::splat(-0.5), face, [3; 4]);
            }
        });
        // Zero is outside the baked AO range and selects per-instance light in the voxel shader.
        for uv in &mut mesh.uv1 {
            uv[1] = 0.;
        }
        mesh
    }
}

/// Meshes of one chunk, split by render pass.
#[derive(Clone, Debug, Default, PartialEq, TypedBuilder)]
pub struct ChunkMeshData {
    /// Opaque faces, drawn without alpha testing so early depth rejection stays enabled.
    #[builder(default)]
    pub solid: MeshBuffers,
    /// Cutout faces such as leaves (alpha-tested pass).
    #[builder(default)]
    pub cutout: MeshBuffers,
    /// Translucent faces (blended pass).
    #[builder(default)]
    pub translucent: MeshBuffers,
    /// Disjoint world-space boxes occupied by water, including buried water.
    #[builder(default)]
    pub water: Vec<crate::WaterVolume>,
}

impl ChunkMeshData {
    /// Whether neither pass has anything to draw.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.solid.is_empty()
            && self.cutout.is_empty()
            && self.translucent.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use voxel_block::{BakedFace, Face, TextureRef, TileKey};

    use super::*;

    /// Up-face key with the given unit corners and texture layer.
    fn up_tile(corners: [[f32; 3]; 4], layer: u16) -> TileKey {
        TileKey::new(Face::Up, &corners.map(Vec3::from), layer)
    }

    /// Merged quads stretch positions and tile UVs by their extent.
    #[test]
    fn push_tile_scales_positions_and_uvs() {
        // Up face, r = +X, u = -Z; extent 3 (x) by 2 (z).
        let up = up_tile(
            [[0., 1., 1.], [1., 1., 1.], [1., 1., 0.], [0., 1., 0.]],
            7,
        );
        let mut b = MeshBuffers::default();
        b.push_tile(Vec3::new(4., 0., 4.), up, Vec3::new(3., 1., 2.), 3);
        assert_eq!(b.positions[2], [7.0, 1.0, 4.0]);
        assert_eq!(b.uv0, vec![[0., 2.], [3., 2.], [3., 0.], [0., 0.]]);
        assert_eq!(b.uv1, vec![[7.0, 1.0]; 4]);
        assert_eq!(b.normals, vec![[0.0, 1.0, 0.0]; 4]);
        assert_eq!(b.indices, vec![0, 1, 2, 0, 2, 3]);
    }

    /// Rotated faces tile along their own texture axes.
    #[test]
    fn push_tile_scales_uv_along_rotated_axes() {
        // Up face rotated: r = +Z, u = +X; extent 3 (x) by 2 (z) gives
        // UVs of 2 by 3.
        let up = up_tile(
            [[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]],
            0,
        );
        let mut b = MeshBuffers::default();
        b.push_tile(Vec3::ZERO, up, Vec3::new(3., 1., 2.), 3);
        assert_eq!(b.uv0[2], [2.0, 0.0]);
        assert_eq!(b.uv0[0], [0.0, 3.0]);
    }

    fn quad_at(buffers: &mut MeshBuffers, center: Vec3, ao: [u16; 4]) {
        let face = BakedFace::builder()
            .corners([
                Vec3::new(0.0, 0.0, 0.5),
                Vec3::new(1.0, 0.0, 0.5),
                Vec3::new(1.0, 1.0, 0.5),
                Vec3::new(0.0, 1.0, 0.5),
            ])
            .uvs([glam::Vec2::ZERO; 4])
            .normal(Vec3::Z)
            .texture(TextureRef::default())
            .build();
        buffers.push_face(center - Vec3::splat(0.5), &face, ao);
        buffers.quad_centers.push(center);
    }

    #[test]
    fn sorts_far_quads_first() {
        let mut b = MeshBuffers::default();
        quad_at(&mut b, Vec3::new(10.0, 0.0, 0.0), [3; 4]);
        quad_at(&mut b, Vec3::ZERO, [3; 4]);
        b.sort_back_to_front(Vec3::new(12.0, 0.0, 0.0));
        // The quad at the origin (vertices 4..8) is farthest from the eye.
        assert!(b.indices[..6].iter().all(|i| (4..8).contains(i)));
        assert!(b.indices[6..].iter().all(|i| (0..4).contains(i)));
        assert_eq!(b.quad_centers[0], Vec3::ZERO);
    }

    /// Missing and trailing index groups must never detach a surviving quad from its center.
    #[test]
    fn incomplete_quads_keep_only_matching_centers_and_indices() {
        let indices = [0, 1, 3, 1, 2, 3, 4, 5, 6, 4, 6, 7];
        for (centers, extra) in
            [(vec![1., 3., 8.], vec![8, 9]), (vec![1., 3.], vec![8; 7])]
        {
            let mut buffers = MeshBuffers::builder()
                .indices([indices.as_slice(), &extra].concat())
                .quad_centers(
                    centers.into_iter().map(|x| Vec3::X * x).collect(),
                )
                .build();
            buffers.sort_back_to_front(Vec3::ZERO);
            assert_eq!(buffers.quad_centers, [Vec3::X * 3., Vec3::X]);
            assert_eq!(buffers.indices, [4, 5, 6, 4, 6, 7, 0, 1, 3, 1, 2, 3]);
            buffers.sort_back_to_front(Vec3::X * 10.);
            assert_eq!(buffers.indices, indices);
            assert!(buffers.is_back_to_front(Vec3::X * 10.));
        }
    }

    /// A three-cycle must preserve each quad's diagonal and reuse both owned buffers.
    #[test]
    fn translucent_sort_reuses_geometry_across_reorders() {
        let mut b = MeshBuffers::default();
        for x in [1., 3., 2.] {
            quad_at(&mut b, Vec3::X * x, [0, 3, 3, 3]);
        }
        let allocations = (b.indices.as_ptr(), b.quad_centers.as_ptr());
        let original = b.indices.clone();
        for (eye, order) in [(0., [1, 2, 0]), (4., [0, 2, 1])] {
            b.sort_back_to_front(Vec3::X * eye);
            for (i, q) in order.into_iter().enumerate() {
                assert_eq!(
                    &b.indices[i * 6..i * 6 + 6],
                    &original[q * 6..q * 6 + 6]
                );
            }
            assert_eq!(
                (b.indices.as_ptr(), b.quad_centers.as_ptr()),
                allocations
            );
        }
    }

    #[test]
    fn sorting_preserves_triangle_split() {
        let mut b = MeshBuffers::default();
        quad_at(&mut b, Vec3::ZERO, [3; 4]);
        // Dark corner 0 makes this quad split along the 1-3 diagonal.
        quad_at(&mut b, Vec3::new(5.0, 0.0, 0.0), [0, 3, 3, 3]);
        let flipped: Vec<u32> = b.indices[6..].to_vec();
        b.sort_back_to_front(Vec3::new(-10.0, 0.0, 0.0));
        assert_eq!(&b.indices[..6], flipped.as_slice());
        assert_eq!(&b.indices[6..], &[0, 1, 2, 0, 2, 3]);
    }
}
