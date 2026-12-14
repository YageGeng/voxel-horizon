//! Conversion of mesher output into packed Bevy meshes.

mod editable;
mod facing;
mod plants;
pub use editable::{IntoEditableMesh, MissingPaint};
pub use facing::{FaceDirections, FaceRanges, IndexRuns, TerrainFaces};
pub use plants::IntoPlantMesh;
pub(crate) use plants::PLANT_VERTEX;

use bevy::asset::RenderAssetUsages;
use bevy::math::Vec3A;
use bevy::mesh::{
    Indices, Mesh, MeshVertexAttribute, PrimitiveTopology,
    VertexAttributeValues, VertexFormat,
};
use bevy::shape::Aabb3d;
use voxel_mesh::MeshBuffers;

/// The only vertex attribute of streamed voxel meshes: one 16-byte [`voxel_mesh::PackedVertex`],
/// decoded by the voxel vertex shaders.
pub const PACKED_VERTEX: MeshVertexAttribute = MeshVertexAttribute::new(
    "Voxel_Vertex",
    0x7a0b_9e11,
    VertexFormat::Uint32x4,
);

/// Turns mesher buffers into a Bevy [`Mesh`].
pub trait MeshBuffersExt {
    /// Builds a triangle-list mesh whose only attribute is [`PACKED_VERTEX`],
    /// with the narrowest index width that fits.
    ///
    /// A single attribute lets Bevy upload the vertex buffer in one sequential
    /// write; its explicit `final_aabb` survives extraction because the mesh has
    /// no position attribute for Bevy to recompute it from.
    fn into_mesh(self, usage: RenderAssetUsages) -> Mesh;

    /// [`Self::into_mesh`] without indices, for callers that keep the index stream themselves.
    fn into_vertex_mesh(self, usage: RenderAssetUsages) -> Mesh;
}

impl MeshBuffersExt for MeshBuffers {
    /// Moves the worker indices to Bevy, which narrows them when the vertex count allows it.
    fn into_mesh(mut self, usage: RenderAssetUsages) -> Mesh {
        let indices = std::mem::take(&mut self.indices);
        let mut mesh = self.into_vertex_mesh(usage);
        mesh.insert_indices(Indices::U32(indices));
        mesh.compress_indices();
        mesh
    }

    /// Moves the already packed vertices to Bevy without copying them.
    fn into_vertex_mesh(self, usage: RenderAssetUsages) -> Mesh {
        if self.clamped() > 0 {
            tracing::warn!(
                "packed {} of {} voxel vertices with out-of-range fields clamped",
                self.clamped(),
                self.vertices().len()
            );
        }
        // Without a position attribute Bevy cannot derive bounds itself.
        let bounds = self.bounds().map(|(min, max)| Aabb3d {
            min: Vec3A::from(min),
            max: Vec3A::from(max),
        });
        let mut vertices = self.into_vertices();
        // Workers size buffers for their previous chunk; a mesh kept in the main world
        // would otherwise hold that spare capacity for its whole lifetime.
        if usage.contains(RenderAssetUsages::MAIN_WORLD) {
            vertices.shrink_to_fit();
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, usage)
            .with_inserted_attribute(
                PACKED_VERTEX,
                VertexAttributeValues::Uint32x4(vertices),
            );
        mesh.final_aabb = bounds;
        mesh
    }
}

/// A drawable mesh paired with the original CPU geometry needed for translucent reordering.
pub struct SortableMesh {
    /// Packed geometry available to both the main and render worlds.
    pub mesh: Mesh,
    /// Original triangle pairs and centers in the same order as the mesh indices.
    pub quads: MeshBuffers,
}

impl From<MeshBuffers> for SortableMesh {
    /// Retains the worker's indices and centers and writes the drawable indices directly in their final width.
    fn from(mut buffers: MeshBuffers) -> Self {
        let mut quads = MeshBuffers::builder()
            .indices(std::mem::take(&mut buffers.indices))
            .quad_centers(std::mem::take(&mut buffers.quad_centers))
            .build();
        // A worker sizes its buffers for the previous chunk. Trim unused capacity before retaining them.
        quads.indices.shrink_to_fit();
        quads.quad_centers.shrink_to_fit();
        let mut mesh = buffers.into_vertex_mesh(
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        // Match Bevy's vertex-count cutoff, which reserves the primitive restart index.
        let drawable = if mesh.count_vertices() <= usize::from(u16::MAX) {
            Indices::U16(quads.indices.iter().map(|&i| i as u16).collect())
        } else {
            Indices::U32(quads.indices.clone())
        };
        mesh.insert_indices(drawable);
        Self { mesh, quads }
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::RenderAssetUsages;
    use bevy::math::{Vec2, Vec3};
    use bevy::mesh::{Indices, Mesh, VertexAttributeValues, VertexFormat};
    use voxel_mesh::{MeshBuffers, PackedVertex};

    use super::*;

    /// Unit square in the plane z = 0.5, counter-clockwise seen from +Z.
    const SQUARE: [Vec3; 4] = [
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::new(1.0, 0.0, 0.5),
        Vec3::new(1.0, 1.0, 0.5),
        Vec3::new(0.0, 1.0, 0.5),
    ];

    /// Appends one quad split along `diagonal`, each corner a copy of `vertex` at its position and UV.
    fn push_quad(
        buffers: &mut MeshBuffers,
        corners: [Vec3; 4],
        diagonal: [u32; 6],
        mut vertex: PackedVertex,
    ) {
        let base = u32::try_from(buffers.vertices().len()).unwrap();
        for (i, position) in corners.into_iter().enumerate() {
            vertex.position = position;
            vertex.uv = Vec2::new((i % 2) as f32, (i / 2 % 2) as f32);
            buffers.push(vertex);
        }
        buffers.indices.extend(diagonal.map(|i| base + i));
    }

    /// `count` identical south-facing (+Z) quads.
    fn quads(count: usize) -> MeshBuffers {
        let vertex = PackedVertex::builder()
            .layer(3)
            .light(3)
            .face(PackedVertex::face_code(Vec3::Z))
            .build();
        let mut buffers = MeshBuffers::default();
        for _ in 0..count {
            push_quad(&mut buffers, SQUARE, [0, 1, 2, 0, 2, 3], vertex);
        }
        buffers
    }

    /// Explicit editing consumes the packed mesh and exposes only ordinary mutable attributes.
    #[test]
    fn editing_expands_the_current_geometry_once() {
        let mut source = quads(1);
        let vertex = PackedVertex::builder()
            .layer(4)
            .paint(1)
            .water(true)
            .light(6)
            .face(PackedVertex::TILTED)
            .build();
        push_quad(&mut source, SQUARE, [0, 1, 3, 1, 2, 3], vertex);
        let tint = voxel_block::Paint {
            tint: [20, 30, 40],
            shade: false,
            biome: None,
        };
        let mesh = source
            .into_editable_mesh(&[voxel_block::Paint::default(), tint])
            .unwrap();
        assert!(!mesh.contains_attribute(PACKED_VERTEX));
        assert_eq!(mesh.count_vertices(), 8);
        assert_eq!(
            mesh.indices().unwrap().iter().collect::<Vec<_>>(),
            [0, 1, 2, 0, 2, 3, 4, 5, 7, 5, 6, 7]
        );
        let Some(VertexAttributeValues::Unorm8x4(colors)) =
            mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing editable paint")
        };
        assert_eq!(&colors[..4], &[[255; 4]; 4]);
        assert_eq!(&colors[4..], &[tint.vertex(); 4]);
        let Some(VertexAttributeValues::Float32x2(light)) =
            mesh.attribute(Mesh::ATTRIBUTE_UV_1)
        else {
            panic!("missing editable light")
        };
        assert_eq!(light[0], [3., 1.]);
        assert_eq!(light[4], [4., -2.8]);
        let Some(VertexAttributeValues::Float32x3(normals)) =
            mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
        else {
            panic!("missing editable normals")
        };
        assert_eq!(normals[0], Vec3::Z.to_array());
        assert_eq!(normals[4], Vec3::ZERO.to_array());
    }

    /// A missing palette entry must be reported before an incorrectly colored mesh is uploaded.
    #[test]
    fn editing_rejects_missing_paint() {
        assert_eq!(
            quads(1).into_editable_mesh(&[]).unwrap_err(),
            MissingPaint { index: 0, len: 0 }
        );
    }

    /// Directional draws preserve the exact packed vertex words, paint, and both triangle diagonals.
    #[test]
    fn index_ranges_keep_packed_vertex_words() {
        use voxel_block::Face;
        let count = 2 * TerrainFaces::MIN_QUADS + 1;
        let mut source = MeshBuffers::default();
        for q in 0..count {
            let vertex = PackedVertex::builder().layer(3).light(3).paint(3);
            if q % 2 == 0 {
                let mut corners = SQUARE.map(|p| Vec3::new(-p.z, p.y, p.x));
                if q == 0 {
                    // A tilted quad goes into the mixed draw. Keep the face code axial:
                    // draw visibility must follow the triangle winding.
                    corners[1].x -= 0.75;
                    corners[2].x -= 0.75;
                }
                let west = vertex.face(PackedVertex::face_code(Vec3::NEG_X));
                push_quad(
                    &mut source,
                    corners,
                    [0, 1, 3, 1, 2, 3],
                    west.build(),
                );
            } else {
                let south = vertex.face(PackedVertex::face_code(Vec3::Z));
                push_quad(
                    &mut source,
                    SQUARE,
                    [0, 1, 2, 0, 2, 3],
                    south.build(),
                );
            }
        }
        let original =
            source.clone().into_mesh(RenderAssetUsages::RENDER_WORLD);
        let groups = TerrainFaces::new(source, Face::West.into());
        assert!(groups.additional.is_none());
        let ranges = groups.ranges.unwrap();
        let mesh = groups.primary;
        assert_eq!(mesh.final_aabb, original.final_aabb);
        assert_eq!(original.attributes().count(), 1);
        for (attr, stream) in original.attributes() {
            assert_eq!(
                mesh.attribute(attr.id).unwrap().get_bytes(),
                stream.get_bytes()
            );
        }
        let ordered: Vec<_> = mesh.indices().unwrap().iter().collect();
        let source: Vec<_> = original.indices().unwrap().iter().collect();
        let mut visited = vec![false; count];
        for quad in ordered.as_chunks::<6>().0 {
            let q = quad[0] / 4;
            assert!(!std::mem::replace(&mut visited[q], true));
            assert_eq!(quad, &source[6 * q..6 * q + 6]);
        }
        assert!(visited.into_iter().all(|x| x));
        let visible = |hidden| {
            ranges
                .visible(hidden)
                .iter()
                .flat_map(|r| {
                    ordered[r.start as usize..r.end as usize]
                        .as_chunks::<6>()
                        .0
                        .iter()
                        .map(|q| q[0] / 4)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            visible(Face::West.into()),
            std::iter::once(0)
                .chain((1..count).step_by(2))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            visible(Face::South.into()),
            (0..count).step_by(2).collect::<Vec<_>>()
        );
        assert_eq!(
            ranges
                .visible(FaceDirections::default())
                .iter()
                .collect::<Vec<_>>(),
            vec![0..(6 * count) as u32]
        );
    }

    /// An all-back-facing draw needs no split; independently sorted indices keep the original draw order.
    #[test]
    fn homogeneous_and_reordered_quads_keep_a_single_mesh() {
        use voxel_block::Face;
        let side = FaceDirections::from(Face::South);
        let mut source = quads(TerrainFaces::MIN_QUADS);
        let grouped = TerrainFaces::new(source.clone(), side);
        assert_eq!(grouped.primary_directions, Some(side));
        assert!(grouped.additional.is_none());
        source.indices.rotate_left(6);
        let expected = source.indices.clone();
        let grouped = TerrainFaces::new(source, side);
        assert!(grouped.primary_directions.is_none());
        assert!(grouped.additional.is_none());
        assert!(
            grouped
                .primary
                .indices()
                .unwrap()
                .iter()
                .eq(expected.into_iter().map(|i| i as usize))
        );
    }

    /// The mesh holds exactly the worker's packed words as its single attribute, plus the pushed bounds.
    #[test]
    fn into_mesh_moves_the_packed_words_and_bounds() {
        let buffers = quads(1);
        let words = buffers.vertices().to_vec();
        let mesh = buffers.into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert_eq!(mesh.attributes().count(), 1);
        assert!(!mesh.contains_attribute(Mesh::ATTRIBUTE_POSITION));
        let (attribute, values) = mesh.attributes().next().unwrap();
        assert_eq!(attribute.format, VertexFormat::Uint32x4);
        assert!(
            matches!(values, VertexAttributeValues::Uint32x4(w) if *w == words)
        );
        let bounds = mesh.final_aabb.unwrap();
        assert_eq!(bounds.min.to_array(), [0.0, 0.0, 0.5]);
        assert_eq!(bounds.max.to_array(), [1.0, 1.0, 0.5]);
    }

    /// A mesh retained in the main world drops the worker's spare vertex capacity.
    #[test]
    fn sortable_mesh_keeps_only_used_vertex_capacity() {
        let mut buffers = MeshBuffers::with_quad_capacity(64);
        push_quad(
            &mut buffers,
            SQUARE,
            [0, 1, 2, 0, 2, 3],
            PackedVertex::default(),
        );
        buffers.quad_centers.push(Vec3::ZERO);
        let sortable = SortableMesh::from(buffers);
        let Some(VertexAttributeValues::Uint32x4(words)) =
            sortable.mesh.attribute(PACKED_VERTEX)
        else {
            panic!("missing packed attribute");
        };
        assert_eq!(words.capacity(), 4);
        assert!(
            matches!(sortable.mesh.indices(), Some(Indices::U16(i)) if i.len() == 6)
        );
        assert_eq!(sortable.quads.indices, [0, 1, 2, 0, 2, 3]);
    }

    #[test]
    fn render_world_mesh_keeps_bounds_after_extraction() {
        // Extraction (`take_gpu_data`) recomputes `final_aabb` from the
        // positions; it must survive, or the GPU cannot place the mesh.
        let mut mesh = quads(1).into_mesh(RenderAssetUsages::RENDER_WORLD);
        let gpu = mesh.take_gpu_data().unwrap();
        assert!(gpu.final_aabb.is_some());
    }

    #[test]
    fn small_mesh_uses_u16_indices() {
        let mesh = quads(1).into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert!(
            matches!(mesh.indices(), Some(Indices::U16(i)) if i.len() == 6)
        );
    }

    /// Buffers with `n` vertices and one triangle reaching the last one.
    fn vertices(n: u32) -> MeshBuffers {
        let mut buffers =
            MeshBuffers::builder().indices(vec![0, n - 1, 1]).build();
        for _ in 0..n {
            buffers.push(PackedVertex::default());
        }
        buffers
    }

    #[test]
    fn index_width_switches_at_65535_vertices() {
        let widest_u16 =
            vertices(65_535).into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert!(
            matches!(widest_u16.indices(), Some(Indices::U16(i)) if i == &[0, 65_534, 1])
        );
        let first_u32 =
            vertices(65_536).into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert!(
            matches!(first_u32.indices(), Some(Indices::U32(i)) if i == &[0, 65_535, 1])
        );
    }
}
