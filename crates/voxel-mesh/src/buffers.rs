//! Vertex buffers produced by the mesher, already in the packed GPU vertex layout.

use std::ops::Range;

use glam::{UVec3, Vec2, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{BakedFace, TileKey, ViewMedium};

use crate::{PackedVertex, WaterCurrent};

/// One render layer's vertices; four vertices and six indices per quad.
#[derive(Clone, Debug, Default, PartialEq, TypedBuilder)]
pub struct MeshBuffers {
    /// GPU-ready [`PackedVertex`] words, appended only through [`MeshBuffers::push`].
    #[builder(default, setter(skip))]
    vertices: Vec<[u32; 4]>,
    /// Triangle list.
    #[builder(default)]
    pub indices: Vec<u32>,
    /// Chunk-local centre per quad; filled only for translucent buffers.
    #[builder(default)]
    pub quad_centers: Vec<Vec3>,
    /// Minimum and maximum of every pushed position.
    #[builder(default, setter(skip))]
    bounds: Option<(UVec3, UVec3)>,
    /// Vertices with a field outside the packed range, saturated on encoding.
    #[builder(default, setter(skip))]
    clamped: usize,
}

impl MeshBuffers {
    /// Matches the four ambient occlusion levels in the voxel vertex shader.
    pub const AO_BRIGHTNESS: [f32; 4] = [0.45, 0.6, 0.8, 1.0];

    /// Empty buffers with room for `quads` quads.
    #[must_use]
    pub fn with_quad_capacity(quads: usize) -> Self {
        let mut buffers = Self::builder()
            .indices(Vec::with_capacity(quads * 6))
            .build();
        buffers.vertices.reserve(quads * 4);
        buffers
    }

    /// GPU-ready words of every vertex, in buffer order.
    #[must_use]
    pub fn vertices(&self) -> &[[u32; 4]] {
        &self.vertices
    }

    /// Minimum and maximum of every pushed position, or `None` when empty.
    #[must_use]
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.bounds.map(|(min, max)| {
            (
                PackedVertex::grid_position(min),
                PackedVertex::grid_position(max),
            )
        })
    }

    /// Number of vertices with a field saturated on encoding.
    #[must_use]
    pub fn clamped(&self) -> usize {
        self.clamped
    }

    /// Hands the vertex words over, for example to a GPU mesh.
    #[must_use]
    pub fn into_vertices(self) -> Vec<[u32; 4]> {
        self.vertices
    }

    /// Encodes one vertex, growing the bounds and counting saturated fields.
    pub fn push(&mut self, vertex: PackedVertex) {
        let (words, clamped, p) = vertex.encode_with_position();
        self.vertices.push(words);
        self.clamped += usize::from(clamped);
        self.bounds = Some(
            self.bounds
                .map_or((p, p), |(min, max)| (min.min(p), max.max(p))),
        );
    }

    /// Whether there is nothing to draw.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Number of quads.
    #[must_use]
    pub fn quad_count(&self) -> usize {
        self.vertices.len() / 4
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
        neighbors: u8,
    ) {
        let mut surface = PackedVertex::surface(
            face.normal,
            face.texture.base_layer,
            face.paint,
            false,
        );
        // Nonuniform AO must carry the same adjacency as a greedy tile.
        surface.neighbors = neighbors;
        self.push_quad(
            face.corners.map(|c| origin + c),
            face.uvs,
            surface,
            shades,
            None,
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
        self.push_blended(
            origin,
            crate::SurfaceQuad::clipped(face, height),
            PackedVertex::surface(
                face.normal,
                face.texture.base_layer,
                face.paint,
                medium == ViewMedium::Water,
            ),
            shades,
            None,
        );
    }

    /// Keep the geometric face for culling and editable meshes. Moving water
    /// carries a second, continuous direction for its lighting and texture.
    pub(crate) fn push_fluid_face(
        &mut self,
        origin: Vec3,
        fluid: crate::fluid::FluidQuad,
        face: &BakedFace,
        light: u16,
    ) {
        let quad = fluid.surface;
        // Preserve the original tilted-face code for ordinary and editable
        // water. Streamed sheets override only the lighting normal.
        let [first, ..] = quad.corners;
        let normal = if face.normal.y > 0.5
            && quad
                .corners
                .iter()
                .any(|p| (p.y - first.y).abs() > f32::EPSILON)
        {
            Vec3::ZERO
        } else {
            face.normal
        };
        let layer = fluid.layer.unwrap_or(face.texture.base_layer);
        // Water is the only fluid; its faces keep the water medium's optics.
        let mut surface =
            PackedVertex::surface(normal, layer, face.paint, true);
        surface.flowing = fluid.layer.is_some();
        // Moving faces reuse the two AO bits for current strength. Keep the
        // same shades for diagonal selection and for the packed vertices.
        let shades = fluid.currents.map_or([light | 3; 4], |currents| {
            currents.map(|current| light | current.strength())
        });
        self.push_blended(origin, quad, surface, shades, fluid.currents);
    }

    /// Appends one blended quad, keeping its center for back-to-front sorting.
    // Keep the absence of currents visible to the translucent cube call site.
    #[inline]
    fn push_blended(
        &mut self,
        origin: Vec3,
        quad: crate::SurfaceQuad,
        surface: PackedVertex,
        shades: [u16; 4],
        currents: Option<[WaterCurrent; 4]>,
    ) {
        self.quad_centers
            .push(origin + quad.corners.iter().copied().sum::<Vec3>() / 4.0);
        self.push_quad(
            quad.corners.map(|corner| origin + corner),
            quad.uvs,
            surface,
            shades,
            currents,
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
        let mut surface = PackedVertex::surface(
            tile.side.normal().as_vec3(),
            tile.layer,
            tile.paint,
            false,
        );
        // Every cell in this rectangle has an identical seam mask.
        surface.neighbors = tile.neighbors;
        self.push_quad(
            corners.map(|c| origin + c * extent),
            TileKey::UVS.map(|uv| uv * scale),
            surface,
            [shade; 4],
            None,
        );
    }

    /// Writes four vertices and six indices of one quad with chunk-local `corners`
    /// and packed per-corner light and AO; `surface` carries the fields shared by all corners.
    // Inlining eliminates the current array and per-vertex test on the common dry path.
    #[inline(always)]
    fn push_quad(
        &mut self,
        corners: [Vec3; 4],
        uvs: [Vec2; 4],
        mut surface: PackedVertex,
        shades: [u16; 4],
        currents: Option<[WaterCurrent; 4]>,
    ) {
        // Keep one winding and emission path for all passes, including moving water.
        for (index, ((corner, uv), light)) in
            corners.into_iter().zip(uvs).zip(shades).enumerate()
        {
            surface.position = corner;
            surface.uv = uv;
            surface.light = light;
            surface.current = currents
                .as_ref()
                .and_then(|values| values.get(index))
                .copied();
            self.push(surface);
        }
        let base = u32::try_from(self.vertices.len() - 4).unwrap_or(u32::MAX);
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
        Self::cropped(state, [Vec2::ZERO, Vec2::ONE])
    }
}

impl From<&voxel_block::ItemModel> for MeshBuffers {
    /// Builds a dropped or held item centered on the origin, lit by its instance tag.
    fn from(model: &voxel_block::ItemModel) -> Self {
        let mut mesh = Self::default();
        for face in &model.faces {
            mesh.push_item_face(face, face.uvs);
        }
        mesh
    }
}

impl MeshBuffers {
    /// Builds an isolated model centered on its block whose faces show only the `[min, max]`
    /// fraction of their authored UV rectangles, as small fragments of the block do.
    #[must_use]
    pub fn cropped(
        state: &voxel_block::BlockState,
        [min, max]: [Vec2; 2],
    ) -> Self {
        let mut mesh = Self::default();
        // Window corners in face parameters: bottom-left, bottom-right, top-right, top-left.
        let window = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]
            .map(|p| min + p * (max - min));
        state.for_each_face_group(glam::IVec3::ZERO, |group| {
            for face in group {
                mesh.push_item_face(face, window.map(|p| face.uv_at(p)));
            }
        });
        mesh
    }

    /// Adds one face of an isolated model centered on the origin with the given corner UVs.
    fn push_item_face(
        &mut self,
        face: &voxel_block::BakedFace,
        uvs: [Vec2; 4],
    ) {
        let mut surface = PackedVertex::surface(
            face.normal,
            face.texture.base_layer,
            face.paint,
            false,
        );
        // Item models take their cell light from the per-instance mesh tag instead.
        surface.item_light = true;
        // Atlas cells supply their exact pigment and mask without using any of the 4096 paints.
        surface.voxel = face.voxel;
        self.push_quad(
            face.corners.map(|c| c - Vec3::splat(0.5)),
            uvs,
            surface,
            [0; 4],
            None,
        );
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
    /// One placement per ground plant, irrespective of its voxel or LOD count.
    #[builder(default)]
    pub plants: Vec<crate::PlantInstance>,
    /// Disjoint world-space boxes occupied by water, including buried water.
    #[builder(default)]
    pub water: Vec<crate::WaterVolume>,
    /// Only active falling columns produce landing candidates for particle emission.
    #[builder(default)]
    pub impacts: Vec<crate::WaterImpact>,
    /// Exposed flow samples from the same snapshot, without a second voxel pass.
    #[builder(default)]
    pub flows: Vec<crate::WaterFlow>,
}

impl ChunkMeshData {
    /// Whether neither pass has anything to draw.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.solid.is_empty()
            && self.cutout.is_empty()
            && self.plants.is_empty()
            && self.translucent.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use voxel_block::{BakedFace, Face, TextureRef, TileKey};

    use super::*;

    /// Decoded vertices of `b`, in buffer order.
    fn decoded(b: &MeshBuffers) -> Vec<PackedVertex> {
        b.vertices()
            .iter()
            .map(|&w| PackedVertex::from(w))
            .collect()
    }

    /// Up-face key with the given unit corners and texture layer.
    fn up_tile(corners: [[f32; 3]; 4], layer: u16) -> TileKey {
        TileKey::new(Face::Up, &corners.map(Vec3::from), layer)
    }

    /// Bounds enclose exactly the coordinates reconstructed by the vertex shader.
    #[test]
    fn bounds_match_quantized_and_saturated_positions() {
        let mut mesh = MeshBuffers::default();
        for position in [Vec3::splat(0.00004), Vec3::new(70., -10., 0.00004)] {
            mesh.push(PackedVertex::builder().position(position).build());
        }
        let a = PackedVertex::decode_position(mesh.vertices()[0]);
        let b = PackedVertex::decode_position(mesh.vertices()[1]);
        assert_eq!(mesh.bounds(), Some((a.min(b), a.max(b))));
    }

    /// Item models mesh every face once and take their light from the instance tag.
    #[test]
    fn item_model_mesh_has_one_quad_per_face() {
        let model = voxel_block::ItemModel::generated(
            TextureRef { base_layer: 7 },
            16,
            |t| t.y == 4 && (3..=4).contains(&t.x),
            voxel_block::ItemDisplay::default(),
        );
        let mesh = MeshBuffers::from(&model);
        assert_eq!(mesh.quad_count(), 8);
        assert!(decoded(&mesh).iter().all(|v| v.item_light));
    }

    /// Every extruded triangle winds counter-clockwise around its face normal, so the visible
    /// side of each face is the one its lighting normal points to.
    #[test]
    fn item_model_triangles_wind_around_their_normals() {
        let model = voxel_block::ItemModel::generated(
            TextureRef { base_layer: 7 },
            16,
            |t| (3..=5).contains(&t.x) && (2..=4).contains(&t.y),
            voxel_block::ItemDisplay::default(),
        );
        let mesh = MeshBuffers::from(&model);
        let vertices = decoded(&mesh);
        // Each face appends four corners and two triangles, in face order.
        let (quads, _) = mesh.indices.as_chunks::<6>();
        for (quad, face) in quads.iter().zip(&model.faces) {
            for triangle in quad.as_chunks::<3>().0 {
                let [a, b, c] = triangle.map(|i| vertices[i as usize].position);
                let winding = (b - a).cross(c - a).normalize();
                assert!(
                    winding.abs_diff_eq(face.normal, 1e-3),
                    "{winding} vs {}",
                    face.normal
                );
            }
        }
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
        let v: Vec<_> = decoded(&b);
        assert_eq!(v[2].position, Vec3::new(7.0, 1.0, 4.0));
        assert_eq!(
            v.iter().map(|v| v.uv.to_array()).collect::<Vec<_>>(),
            [[0., 2.], [3., 2.], [3., 0.], [0., 0.]]
        );
        let up = PackedVertex::face_code(Vec3::Y);
        assert!(v.iter().all(|v| (v.layer, v.light, v.face) == (7, 3, up)));
        assert_eq!(
            b.bounds(),
            Some((Vec3::new(4., 1., 4.), Vec3::new(7., 1., 6.)))
        );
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
        let v: Vec<_> = decoded(&b);
        assert_eq!(v[2].uv, Vec2::new(2.0, 0.0));
        assert_eq!(v[0].uv, Vec2::new(0.0, 3.0));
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
        buffers.push_face(center - Vec3::splat(0.5), &face, ao, 0);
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

    /// A crop shows the matching part of each face's own UV rectangle; the full window is the item model.
    #[test]
    fn cropped_models_map_each_face_into_its_window() {
        // A mirrored face whose authored U runs right to left over the texture's right half.
        let authored = [
            Vec2::new(1., 1.),
            Vec2::new(0.5, 1.),
            Vec2::new(0.5, 0.),
            Vec2::new(1., 0.),
        ];
        let face = BakedFace::builder()
            .corners([Vec3::ZERO, Vec3::X, Vec3::new(1., 1., 0.), Vec3::Y])
            .uvs(authored)
            .normal(Vec3::NEG_Z)
            .texture(TextureRef { base_layer: 3 })
            .build();
        let state = voxel_block::BlockState::builder()
            .block(1)
            .faces(vec![face])
            .build();
        let uvs = |mesh: &MeshBuffers| {
            decoded(mesh).iter().map(|v| v.uv).collect::<Vec<_>>()
        };
        assert_eq!(uvs(&MeshBuffers::from(&state)), authored);
        let window = [Vec2::splat(0.25), Vec2::splat(0.5)];
        assert_eq!(
            uvs(&MeshBuffers::cropped(&state, window)),
            [
                Vec2::new(0.875, 0.75),
                Vec2::new(0.75, 0.75),
                Vec2::new(0.75, 0.5),
                Vec2::new(0.875, 0.5),
            ]
        );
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
