//! Stream a compact box for each plant, sharing all five voxel grids across chunks.
//! Only the nonempty cells found in the fragment stage write depth or cast a shadow.

use bevy::asset::RenderAssetUsages;
use bevy::math::Vec3A;
use bevy::mesh::{
    Indices, Mesh, MeshVertexAttribute, PrimitiveTopology,
    VertexAttributeValues, VertexFormat,
};
use bevy::shape::Aabb3d;
use voxel_block::plant::{OVERHANG, layout};
use voxel_mesh::PlantInstance;

/// Bits 0..15 are x/z/y, 15..18 identify the corner and 18..28 carry light and turn.
pub(crate) const PLANT_VERTEX: MeshVertexAttribute = MeshVertexAttribute::new(
    "Plant_Vertex",
    0x7a0b_9e12,
    VertexFormat::Uint32x2,
);

/// Build one draw per populated chunk, without allocating a Bevy entity per stem.
pub trait IntoPlantMesh {
    /// Create the proxy mesh on the same worker as the rest of the terrain.
    fn into_plant_mesh(self) -> Option<Mesh>;
}

impl IntoPlantMesh for Vec<PlantInstance> {
    /// The shader reads the exit faces so looking out from inside a clump still works.
    fn into_plant_mesh(self) -> Option<Mesh> {
        if self.is_empty() {
            return None;
        }
        // Outward facing, corner bits from low to high are x, y, z.
        const BOX: [u16; 36] = [
            4, 5, 7, 4, 7, 6, 1, 0, 2, 1, 2, 3, 5, 1, 3, 5, 3, 7, 0, 4, 6, 0,
            6, 2, 6, 7, 3, 6, 3, 2, 0, 1, 5, 0, 5, 4,
        ];
        // Match Bevy's primitive restart boundary. Write the final index
        // width directly instead of allocating and compressing a u32 buffer.
        let count = self.len();
        let indices = if count <= usize::from(u16::MAX) / 8 {
            Indices::U16(
                (0..count as u16)
                    .flat_map(|i| BOX.map(|corner| i * 8 + corner))
                    .collect(),
            )
        } else {
            Indices::U32(
                (0..count as u32)
                    .flat_map(|i| BOX.map(|corner| i * 8 + u32::from(corner)))
                    .collect(),
            )
        };
        let mut vertices = Vec::with_capacity(count * 8);
        let mut min = Vec3A::splat(f32::INFINITY);
        let mut max = Vec3A::splat(f32::NEG_INFINITY);
        for plant in self {
            let root = plant.cell.as_ivec3().as_vec3a();
            min = min.min(root);
            max = max.max(root);
            let placement =
                plant.cell.index() as u32 | (u32::from(plant.lighting) << 18);
            vertices.extend(
                (0..8u32)
                    .map(|corner| [placement | (corner << 15), plant.model]),
            );
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(
            PLANT_VERTEX,
            VertexAttributeValues::Uint32x2(vertices),
        )
        .with_inserted_indices(indices);
        // Include the tip of the tallest plant even at maximum wind shear.
        let height = 1. + OVERHANG.y;
        let reach = (layout::MAX_WIDTH - 1.) * 0.5 + layout::SHEAR * height;
        let pad = Vec3A::new(reach, 0., reach);
        mesh.final_aabb = Some(Aabb3d {
            min: min - pad,
            max: max + pad + Vec3A::new(1., height, 1.),
        });
        Some(mesh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_chunk::LocalPos;

    /// Exercise both index widths and verify every box references only its eight corners.
    #[test]
    fn plant_indices_respect_the_restart_index() {
        let plant = PlantInstance {
            cell: LocalPos::from_index(0).unwrap(),
            model: 0,
            lighting: 0,
        };
        for count in [1, 826, 8191, 8192] {
            let mesh = vec![plant; count].into_plant_mesh().unwrap();
            let indices = mesh.indices().unwrap();
            assert_eq!(matches!(indices, Indices::U16(_)), count < 8192);
            assert_eq!(mesh.count_vertices(), count * 8);
            assert_eq!(indices.len(), count * 36);
            assert!(indices.iter().enumerate().all(|(i, v)| i / 36 == v / 8));
            assert_eq!(indices.iter().max(), Some(count * 8 - 1));
        }
    }
}
