//! Conversion of mesher output into Bevy meshes.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
use voxel_mesh::MeshBuffers;

/// Turns mesher buffers into a Bevy [`Mesh`].
pub trait MeshBuffersExt {
    /// Builds a triangle-list mesh with position, normal, both UV sets,
    /// colour and `u32` indices.
    fn into_mesh(self, usage: RenderAssetUsages) -> Mesh;
}

impl MeshBuffersExt for MeshBuffers {
    fn into_mesh(self, usage: RenderAssetUsages) -> Mesh {
        Mesh::new(PrimitiveTopology::TriangleList, usage)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uv0)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, self.uv1)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
            .with_inserted_indices(Indices::U32(self.indices))
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::{Indices, Mesh};
    use voxel_mesh::MeshBuffers;

    use super::*;

    #[test]
    fn into_mesh_sets_all_voxel_attributes() {
        let buffers = MeshBuffers::builder()
            .positions(vec![[0.0; 3]; 4])
            .normals(vec![[0.0, 1.0, 0.0]; 4])
            .uv0(vec![[0.0; 2]; 4])
            .uv1(vec![[3.0, 1.0]; 4])
            .colors(vec![[1.0; 4]; 4])
            .indices(vec![0, 1, 2, 0, 2, 3])
            .build();
        let mesh = buffers.into_mesh(RenderAssetUsages::RENDER_WORLD);
        for attribute in [
            Mesh::ATTRIBUTE_POSITION,
            Mesh::ATTRIBUTE_NORMAL,
            Mesh::ATTRIBUTE_UV_0,
            Mesh::ATTRIBUTE_UV_1,
            Mesh::ATTRIBUTE_COLOR,
        ] {
            assert!(mesh.contains_attribute(attribute), "{attribute:?}");
        }
        assert!(
            matches!(mesh.indices(), Some(Indices::U32(i)) if i.len() == 6)
        );
    }
}
