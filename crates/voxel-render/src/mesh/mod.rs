//! Conversion of mesher output into compressed Bevy meshes.

mod facing;
pub use facing::{FaceDirections, FaceRanges, IndexRuns, TerrainFaces};

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{
    Indices, Mesh, MeshVertexAttribute, PrimitiveTopology,
    VertexAttributeValues, VertexFormat,
};
use voxel_mesh::MeshBuffers;

/// Turns mesher buffers into a Bevy [`Mesh`].
pub trait MeshBuffersExt {
    /// Builds a triangle-list mesh with normal and both UV sets
    /// compressed by Bevy's attribute compression (24 bytes per plain vertex, plus 4 for optional paint)
    /// and the narrowest index width that fits.
    ///
    /// Positions stay `Float32x3`: Bevy 0.20 recomputes `final_aabb` from
    /// the positions when a render-world-only mesh is extracted and cannot
    /// read compressed ones, which would collapse the mesh to a point.
    fn into_mesh(self, usage: RenderAssetUsages) -> Mesh;
}

impl MeshBuffersExt for MeshBuffers {
    /// Transfers the worker indices to Bevy, which narrows them when the vertex count allows it.
    fn into_mesh(mut self, usage: RenderAssetUsages) -> Mesh {
        let indices = std::mem::take(&mut self.indices);
        let mut mesh = compressed_vertices(self, usage);
        mesh.insert_indices(Indices::U32(indices));
        mesh.compress_indices();
        mesh
    }
}

/// A drawable mesh paired with the original CPU geometry needed for translucent reordering.
pub struct SortableMesh {
    /// Compressed geometry available to both the main and render worlds.
    pub mesh: Mesh,
    /// Original triangle pairs and centers in the same order as the mesh indices.
    pub quads: MeshBuffers,
}

impl From<MeshBuffers> for SortableMesh {
    /// Keeps the worker's indices and writes the render mesh directly in its final index format.
    fn from(mut buffers: MeshBuffers) -> Self {
        // A worker sizes its buffers for the previous chunk. Trim unused capacity before retaining them.
        buffers.positions.shrink_to_fit();
        let mut indices = std::mem::take(&mut buffers.indices);
        indices.shrink_to_fit();
        let mut centers = std::mem::take(&mut buffers.quad_centers);
        centers.shrink_to_fit();
        let mut mesh = compressed_vertices(
            buffers,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        // Match Bevy's vertex-count cutoff, which reserves the primitive restart index.
        let drawable = if mesh.count_vertices() <= usize::from(u16::MAX) {
            Indices::U16(indices.iter().map(|&i| i as u16).collect())
        } else {
            Indices::U32(indices.clone())
        };
        mesh.insert_indices(drawable);
        Self {
            mesh,
            quads: MeshBuffers::builder()
                .indices(indices)
                .quad_centers(centers)
                .build(),
        }
    }
}

/// Transfers vertex streams and applies the same attribute encoding to both terrain layers.
fn compressed_vertices(buffers: MeshBuffers, usage: RenderAssetUsages) -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, usage)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, buffers.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, buffers.normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, buffers.uv0)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, buffers.uv1);
    if !buffers.colors.is_empty() {
        mesh.insert_attribute(
            MeshVertexAttribute {
                format: VertexFormat::Unorm8x4,
                ..Mesh::ATTRIBUTE_COLOR
            },
            VertexAttributeValues::Unorm8x4(buffers.colors),
        );
    }
    // A failure leaves the rest uncompressed; the mesh still renders,
    // it only costs more memory. The error names the attribute.
    let compressed = mesh
        .compress_normals()
        .and_then(Mesh::compress_uv0)
        .and_then(Mesh::compress_uv1);
    if let Err(err) = compressed {
        tracing::warn!("mesh compression failed: {}", err);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::{
        Indices, Mesh, MeshVertexAttribute, VertexAttributeValues, VertexFormat,
    };
    use voxel_mesh::MeshBuffers;

    use super::*;

    /// Quads (one per four `uv1` entries) in the plane z = 0.5, each
    /// corner carrying its `uv1` value.
    fn quads(uv1: &[[f32; 2]]) -> MeshBuffers {
        let n = uv1.len();
        let corners = [
            [0.0, 0.0, 0.5],
            [1.0, 0.0, 0.5],
            [1.0, 1.0, 0.5],
            [0.0, 1.0, 0.5],
        ];
        let quad_count = u32::try_from(n / 4).unwrap();
        MeshBuffers::builder()
            .positions((0..n).map(|i| corners[i % 4]).collect())
            .normals(vec![[0.0, 0.0, 1.0]; n])
            .uv0(
                (0..n)
                    .map(|i| [(i % 2) as f32, (i / 2 % 2) as f32])
                    .collect(),
            )
            .uv1(uv1.to_vec())
            .indices(
                (0..quad_count)
                    .flat_map(|q| [0, 1, 2, 0, 2, 3].map(|i| q * 4 + i))
                    .collect(),
            )
            .build()
    }

    /// Vertex format of `attr` in `mesh`, if present.
    fn format(mesh: &Mesh, attr: MeshVertexAttribute) -> Option<VertexFormat> {
        mesh.attributes()
            .find(|(m, _)| m.id == attr.id)
            .map(|(m, _)| m.format)
    }

    /// UV1 values decoded from Unorm16 with the mesh's UV1 range.
    fn decoded_uv1(mesh: &Mesh) -> Vec<[f32; 2]> {
        let range = mesh.final_uv_ranges[1].unwrap();
        let Some(VertexAttributeValues::Unorm16x2(q)) =
            mesh.attribute(Mesh::ATTRIBUTE_UV_1)
        else {
            panic!("UV1 is not Unorm16x2");
        };
        q.iter()
            .map(|v| {
                let t = [f32::from(v[0]), f32::from(v[1])].map(|c| c / 65535.0);
                [
                    range.min.x + t[0] * (range.max.x - range.min.x),
                    range.min.y + t[1] * (range.max.y - range.min.y),
                ]
            })
            .collect()
    }

    /// Directional draws preserve the exact packed attributes, tint, and both triangle diagonals.
    #[test]
    fn index_ranges_keep_vertex_bytes_and_original_quantization_ranges() {
        use voxel_block::Face;
        let count = 2 * TerrainFaces::MIN_QUADS + 1;
        let mut source = quads(&vec![[3.0, 0.8]; 4 * count]);
        source.colors = vec![[24, 198, 73, 255]; source.positions.len()];
        for (q, normals) in
            source.normals.as_chunks_mut::<4>().0.iter_mut().enumerate()
        {
            let west = q % 2 == 0;
            if west {
                normals.fill([-1., 0., 0.]);
                for p in &mut source.positions[q * 4..q * 4 + 4] {
                    *p = [-p[2], p[1], p[0]];
                }
                source.uv1[q * 4] = [8., 31.2];
                source.uv0[q * 4 + 1] = [7., 3.];
                source.indices[q * 6..q * 6 + 6].copy_from_slice(
                    &[0, 1, 3, 1, 2, 3].map(|i| (q * 4) as u32 + i),
                );
            }
        }
        // A tilted quad goes into the mixed draw, including its full-resolution geometry.
        // Keep the authored normal axial: draw visibility must follow the triangle winding.
        source.positions[1][0] -= 0.75;
        source.positions[2][0] -= 0.75;
        let original =
            source.clone().into_mesh(RenderAssetUsages::RENDER_WORLD);
        let groups = TerrainFaces::new(source, Face::West.into());
        assert!(groups.additional.is_none());
        let ranges = groups.ranges.unwrap();
        let mesh = groups.primary;
        assert_eq!(mesh.final_uv_ranges, original.final_uv_ranges);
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
        let mut source = quads(&vec![[3.0, 0.8]; 4 * TerrainFaces::MIN_QUADS]);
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

    #[test]
    fn into_mesh_compresses_all_attributes() {
        let mesh =
            quads(&[[3.0, 0.8]; 4]).into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert_eq!(
            format(&mesh, Mesh::ATTRIBUTE_POSITION),
            Some(VertexFormat::Float32x3)
        );
        assert_eq!(
            format(&mesh, Mesh::ATTRIBUTE_NORMAL),
            Some(VertexFormat::Snorm16x2)
        );
        assert_eq!(
            format(&mesh, Mesh::ATTRIBUTE_UV_0),
            Some(VertexFormat::Unorm16x2)
        );
        assert_eq!(
            format(&mesh, Mesh::ATTRIBUTE_UV_1),
            Some(VertexFormat::Unorm16x2)
        );
        assert!(!mesh.contains_attribute(Mesh::ATTRIBUTE_COLOR));
    }

    /// Painted chunks upload four normalized bytes per vertex, including the shade flag.
    #[test]
    fn painted_vertices_keep_the_packed_color_stream() {
        let mut buffers = quads(&[[0.0, 1.0]; 4]);
        buffers.colors = vec![[17, 42, 201, 0]; 4];
        let mesh = buffers.into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert_eq!(
            format(&mesh, Mesh::ATTRIBUTE_COLOR),
            Some(VertexFormat::Unorm8x4)
        );
        assert!(matches!(mesh.attribute(Mesh::ATTRIBUTE_COLOR),
            Some(VertexAttributeValues::Unorm8x4(values)) if *values == [[17,42,201,0];4]));
    }

    #[test]
    fn render_world_mesh_keeps_bounds_after_extraction() {
        // Extraction (`take_gpu_data`) recomputes `final_aabb` from the
        // positions; it must survive, or the GPU cannot place the mesh.
        let mut mesh =
            quads(&[[3.0, 0.8]; 4]).into_mesh(RenderAssetUsages::RENDER_WORLD);
        let gpu = mesh.take_gpu_data().unwrap();
        assert!(gpu.final_aabb.is_some());
    }

    #[test]
    fn small_mesh_uses_u16_indices() {
        let mesh =
            quads(&[[0.0, 1.0]; 4]).into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert!(
            matches!(mesh.indices(), Some(Indices::U16(i)) if i.len() == 6)
        );
    }

    /// Buffers with `n` vertices and one triangle reaching the last one.
    fn vertices(n: u32) -> MeshBuffers {
        let len = usize::try_from(n).unwrap();
        MeshBuffers::builder()
            .positions(vec![[0.0; 3]; len])
            .normals(vec![[0.0, 1.0, 0.0]; len])
            .uv0(vec![[0.0; 2]; len])
            .uv1(vec![[0.0, 1.0]; len])
            .indices(vec![0, n - 1, 1])
            .build()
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

    #[test]
    fn compressed_uv1_round_trips() {
        // Glass and water can share a compressed mesh; the sign identifies water.
        let uv1 = [
            [3.0, 0.45],
            [3.0, 0.6],
            [3.0, 0.8],
            [3.0, 1.0],
            [7.0, -1.0],
            [7.0, -0.45],
            [7.0, -0.8],
            [7.0, -0.6],
        ];
        let mesh = quads(&uv1).into_mesh(RenderAssetUsages::RENDER_WORLD);
        for (got, want) in decoded_uv1(&mesh).iter().zip(uv1) {
            assert!(
                (got[0] - want[0]).abs() < 0.5
                    && ((got[0] + 0.5).floor() - want[0]).abs() < 1e-6,
                "{got:?} vs {want:?}"
            );
            assert!((got[1] - want[1]).abs() < 1e-4, "{got:?} vs {want:?}");
        }
    }

    /// The compressed UV channel preserves every sky/lamp combination, water sign and interpolable AO.
    #[test]
    fn compressed_lighting_decodes_across_the_signed_range() {
        let mut uv = Vec::new();
        for deficit in 0u8..16 {
            for lamp in 0..16 {
                for sign in [-1.0, 1.0] {
                    for ao in MeshBuffers::AO_BRIGHTNESS {
                        uv.push([
                            0.0,
                            sign * (f32::from(deficit * 16 + lamp) * 2.0 + ao),
                        ]);
                    }
                }
            }
        }
        let mesh = quads(&uv).into_mesh(RenderAssetUsages::RENDER_WORLD);
        for (got, want) in decoded_uv1(&mesh).iter().zip(uv) {
            assert_eq!(got[1].is_sign_negative(), want[1].is_sign_negative());
            assert_eq!(
                (got[1].abs() * 0.5) as i32,
                (want[1].abs() * 0.5) as i32
            );
            // Both signs share a ~1022-unit unorm16 range and retain better than 0.01 AO precision.
            assert!((got[1] - want[1]).abs() < 0.01);
        }
    }

    #[test]
    fn degenerate_ranges_round_trip() {
        let mesh =
            quads(&[[5.0, 1.0]; 4]).into_mesh(RenderAssetUsages::RENDER_WORLD);
        assert!(
            decoded_uv1(&mesh)
                .iter()
                .all(|uv| (uv[0] - 5.0).abs() < 1e-6
                    && (uv[1] - 1.0).abs() < 1e-6)
        );
    }
}
