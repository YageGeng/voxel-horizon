//! Six faces per body part on one small pixel atlas; all meshes use joint-local coordinates.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};

/// The four distinct meshes, with symmetric limbs sharing their handles.
#[derive(Clone, Copy)]
pub(super) enum SkinPart {
    Head,
    Shirt,
    Sleeve,
    Trousers,
}

impl SkinPart {
    /// The original skin is 32 pixels tall from soles to crown.
    pub(super) const PIXEL: f32 = 1.8 / 32.;

    /// Bakes rigid boxes about the neck, shoulders or hips. Each atlas row contains six faces.
    pub(super) fn mesh(self) -> Mesh {
        let (size, row) = match self {
            Self::Head => (Vec3::splat(8.), 0.),
            Self::Shirt => (Vec3::new(8., 12., 4.), 8.),
            Self::Sleeve => (Vec3::new(4., 12., 4.), 20.),
            Self::Trousers => (Vec3::new(4., 12., 4.), 32.),
        };
        let half = size * (0.5 * Self::PIXEL);
        let center = Vec3::Y
            * if matches!(self, Self::Head) {
                half.y
            } else {
                -half.y
            };
        let mut positions = Vec::with_capacity(24);
        let mut normals = Vec::with_capacity(24);
        let mut uvs = Vec::with_capacity(24);
        let mut indices = Vec::with_capacity(36);
        // Winding and texture orientation are defined from the outside of each face.
        for (i, (normal, right, down)) in [
            (Vec3::NEG_Z, Vec3::NEG_X, Vec3::NEG_Y),
            (Vec3::Z, Vec3::X, Vec3::NEG_Y),
            (Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y),
            (Vec3::NEG_X, Vec3::Z, Vec3::NEG_Y),
            (Vec3::Y, Vec3::X, Vec3::Z),
            (Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z),
        ]
        .into_iter()
        .enumerate()
        {
            let base = 4 * i as u16;
            let face = center + normal * half;
            let pixels = Vec2::new(right.dot(size).abs(), down.dot(size).abs());
            for uv in [Vec2::ZERO, Vec2::Y, Vec2::ONE, Vec2::X] {
                let point = face
                    + right * half * (2. * uv.x - 1.)
                    + down * half * (2. * uv.y - 1.);
                positions.push(point.to_array());
                normals.push(normal.to_array());
                uvs.push(
                    ((Vec2::new(8. * i as f32, row) + uv * pixels) / 64.)
                        .to_array(),
                );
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
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U16(indices))
    }
}
