//! Bakes an element's box into a joint-local mesh.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use voxel_block::Face;

use super::{ElementFile, UNITS};

impl ElementFile {
    /// The element's drawn faces as a mesh around its pivot, in metres, or `None` for a bare
    /// joint. Each face's UV rectangle is read with its texture's right and down along the
    /// fixed axes below, so the texgen nets appear upright from outside the box.
    pub(in crate::avatar) fn mesh(&self, texture: Vec2) -> Option<Mesh> {
        if self.faces.is_empty() {
            return None;
        }
        let pivot = Vec3::from_array(self.rotation_origin);
        let (lo, hi) = (
            (Vec3::from_array(self.from) - pivot) / UNITS,
            (Vec3::from_array(self.to) - pivot) / UNITS,
        );
        let (center, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
        let mut positions = Vec::with_capacity(4 * self.faces.len());
        let mut normals = Vec::with_capacity(4 * self.faces.len());
        let mut uvs = Vec::with_capacity(4 * self.faces.len());
        let mut indices = Vec::with_capacity(6 * self.faces.len());
        for (&side, face) in &self.faces {
            // `right` and `down` follow the texture; right × down points into the box.
            let (right, down) = match side {
                Face::Up => (Vec3::NEG_X, Vec3::NEG_Z),
                Face::Down => (Vec3::NEG_X, Vec3::Z),
                Face::East => (Vec3::NEG_Z, Vec3::NEG_Y),
                Face::North => (Vec3::NEG_X, Vec3::NEG_Y),
                Face::West => (Vec3::Z, Vec3::NEG_Y),
                Face::South => (Vec3::X, Vec3::NEG_Y),
            };
            let normal = side.normal().as_vec3();
            let base = positions.len() as u16;
            let corner = center + normal * half;
            let [u1, v1, u2, v2] = face.uv;
            for uv in [Vec2::ZERO, Vec2::Y, Vec2::ONE, Vec2::X] {
                let point = corner
                    + right * half * (2. * uv.x - 1.)
                    + down * half * (2. * uv.y - 1.);
                positions.push(point.to_array());
                normals.push(normal.to_array());
                let texel =
                    Vec2::new(u1, v1) + uv * Vec2::new(u2 - u1, v2 - v1);
                uvs.push((texel / texture).to_array());
            }
            indices.extend([
                base,
                base + 1,
                base + 2,
                base,
                base + 2,
                base + 3,
            ]);
        }
        Some(
            Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::RENDER_WORLD,
            )
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
            .with_inserted_indices(Indices::U16(indices)),
        )
    }
}
