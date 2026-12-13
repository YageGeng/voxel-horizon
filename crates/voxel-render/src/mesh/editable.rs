//! Explicit expansion of packed geometry for callers that edit Bevy vertex attributes.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{
    Indices, Mesh, MeshVertexAttribute, PrimitiveTopology,
    VertexAttributeValues, VertexFormat,
};
use voxel_block::Paint;
use voxel_mesh::{MeshBuffers, PackedVertex};

/// A packed vertex refers to a paint absent from the supplied registry palette.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "voxel paint index {index} exceeds the supplied palette of {len} entries"
)]
pub struct MissingPaint {
    /// Index stored on the vertex.
    pub index: u16,
    /// Number of available paints.
    pub len: usize,
}

/// Opt-in conversion for editing geometry through Bevy's standard mesh attributes.
pub trait IntoEditableMesh {
    /// Consumes the packed geometry and transfers its indices to an editable Bevy mesh.
    /// Positions and UVs retain their packed precision. A zero normal lets the voxel shader
    /// derive tilted normals from the edited geometry. Supply the source registry's `paints()`.
    ///
    /// # Errors
    /// Returns [`MissingPaint`] if a vertex references an absent palette entry.
    fn into_editable_mesh(
        self,
        palette: &[Paint],
    ) -> Result<Mesh, MissingPaint>;
}

impl IntoEditableMesh for MeshBuffers {
    /// Expands each vertex once, only when a caller explicitly requests editable attributes.
    fn into_editable_mesh(
        mut self,
        palette: &[Paint],
    ) -> Result<Mesh, MissingPaint> {
        let indices = std::mem::take(&mut self.indices);
        let count = self.vertices().len();
        let mut positions = Vec::with_capacity(count);
        let mut normals = Vec::with_capacity(count);
        let mut uvs = Vec::with_capacity(count);
        let mut lights = Vec::with_capacity(count);
        let mut colors = Vec::with_capacity(count);
        for words in self.into_vertices() {
            let v = PackedVertex::from(words);
            let Some(paint) = palette.get(usize::from(v.paint)) else {
                let error = MissingPaint {
                    index: v.paint,
                    len: palette.len(),
                };
                tracing::warn!(
                    "cannot expand voxel mesh for editing: {}",
                    error
                );
                return Err(error);
            };
            positions.push(v.position.to_array());
            uvs.push(v.uv.to_array());
            // Alpha 0/255 is the existing shade flag. Reserve 127/128 for pigmented cubes/banks.
            colors.push(if let Some([r, g, b]) = v.pigment {
                let bank = paint.biome == Some(voxel_block::BiomeTint::Grass)
                    && v.normal().y < 0.5;
                [r, g, b, if bank { 128 } else { 127 }]
            } else {
                paint.vertex()
            });

            normals.push(v.normal().to_array());
            // A negative layer addresses the flowing-water texture, just as in packed mode.
            let layer = f32::from(v.layer);
            lights.push([
                if v.flowing { -layer - 1. } else { layer },
                v.signed_light(),
            ]);
        }
        // Leave bounds to Bevy so edits cannot inherit the packed mesh's cached AABB.
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::all(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, lights)
        .with_inserted_attribute(
            MeshVertexAttribute {
                format: VertexFormat::Unorm8x4,
                ..Mesh::ATTRIBUTE_COLOR
            },
            VertexAttributeValues::Unorm8x4(colors),
        )
        .with_inserted_indices(Indices::U32(indices));
        mesh.compress_indices();
        Ok(mesh)
    }
}
