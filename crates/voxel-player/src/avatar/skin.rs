//! Body parts built from layered boxes on one 128×128 atlas, like hair, a nose, sleeves and
//! boots standing proud of the body; every mesh is in its joint's local coordinates.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};

/// The distinct body-part meshes; left and right limbs share theirs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SkinPart {
    Head,
    Chest,
    Hips,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    Shin,
    Foot,
}

/// One box of a part, in texels: its size, its centre relative to the joint, and the atlas
/// origin of its net.
struct Cuboid {
    size: Vec3,
    center: Vec3,
    atlas: Vec2,
}

/// Shorthand for the layout tables: size, centre, atlas origin.
const fn cuboid(size: [f32; 3], center: [f32; 3], atlas: [f32; 2]) -> Cuboid {
    Cuboid {
        size: Vec3::from_array(size),
        center: Vec3::from_array(center),
        atlas: Vec2::from_array(atlas),
    }
}

impl SkinPart {
    /// The player is 64 texels tall from soles to crown.
    pub(super) const TEXEL: f32 = 1.8 / 64.;

    /// Every part, in the order of [`SkinPart::index`].
    pub(super) const ALL: [Self; 9] = [
        Self::Head,
        Self::Chest,
        Self::Hips,
        Self::UpperArm,
        Self::Forearm,
        Self::Hand,
        Self::Thigh,
        Self::Shin,
        Self::Foot,
    ];

    /// Position of this part in [`SkinPart::ALL`].
    pub(super) fn index(self) -> usize {
        self as usize
    }

    /// The part's boxes; the front is -Z. The atlas origins must match `BOXES` in
    /// `tools/texgen/avatar.py`, which paints the skin.
    fn cuboids(self) -> &'static [Cuboid] {
        // Head, then the hair cap overhanging it, the hair down the back, and the nose.
        const HEAD: &[Cuboid] = &[
            cuboid([8., 9., 8.], [0., 4.5, 0.], [0., 0.]),
            cuboid([9., 3., 9.], [0., 8., 0.], [40., 0.]),
            cuboid([9., 6., 2.], [0., 4.5, 4.5], [0., 21.]),
            cuboid([2., 2., 1.], [0., 3.5, -4.5], [100., 21.]),
        ];
        // The broad chest over a narrower waist.
        const CHEST: &[Cuboid] = &[
            cuboid([13., 12., 7.], [0., 11., 0.], [84., 0.]),
            cuboid([11., 5., 6.], [0., 2.5, 0.], [26., 21.]),
        ];
        // Trousers, and the tunic's skirt flaring over them.
        const HIPS: &[Cuboid] = &[
            cuboid([10., 7., 6.], [0., 2.5, 0.], [0., 35.]),
            cuboid([12., 6., 8.], [0., 3.5, 0.], [60., 21.]),
        ];
        // The arm, and a loose short sleeve around the shoulder.
        const UPPER_ARM: &[Cuboid] = &[
            cuboid([4., 11., 4.], [0., -5.5, 0.], [32., 35.]),
            cuboid([5., 5., 5.], [0., -1.5, 0.], [48., 35.]),
        ];
        const FOREARM: &[Cuboid] =
            &[cuboid([3., 10., 3.], [0., -5., 0.], [68., 35.])];
        // The fist, and a thumb wrapped around the front.
        const HAND: &[Cuboid] = &[
            cuboid([3., 4., 3.], [0., -2., 0.], [80., 35.]),
            cuboid([1., 2., 1.], [0., -1.5, -2.], [106., 21.]),
        ];
        const THIGH: &[Cuboid] =
            &[cuboid([5., 15., 5.], [0., -7.5, 0.], [92., 35.])];
        // The leg, and the boot shaft around its lower half.
        const SHIN: &[Cuboid] = &[
            cuboid([4., 14., 4.], [0., -7., 0.], [0., 54.]),
            cuboid([5., 8., 5.], [0., -10., 0.], [16., 54.]),
        ];
        // The foot reaches forward (-Z) from the ankle.
        const FOOT: &[Cuboid] =
            &[cuboid([5., 3., 8.], [0., -1.5, -1.5], [36., 54.])];
        match self {
            Self::Head => HEAD,
            Self::Chest => CHEST,
            Self::Hips => HIPS,
            Self::UpperArm => UPPER_ARM,
            Self::Forearm => FOREARM,
            Self::Hand => HAND,
            Self::Thigh => THIGH,
            Self::Shin => SHIN,
            Self::Foot => FOOT,
        }
    }

    /// Bakes the part's boxes. Each is unwrapped as a die net: top and bottom above the
    /// front, then the right, front, left and back sides in one row, each seen from outside.
    pub(super) fn mesh(self) -> Mesh {
        const ATLAS: Vec2 = Vec2::splat(128.);
        let boxes = self.cuboids();
        let mut positions = Vec::with_capacity(24 * boxes.len());
        let mut normals = Vec::with_capacity(24 * boxes.len());
        let mut uvs = Vec::with_capacity(24 * boxes.len());
        let mut indices = Vec::with_capacity(36 * boxes.len());
        for &Cuboid {
            size,
            center,
            atlas,
        } in boxes
        {
            let (w, d) = (size.x, size.z);
            let half = size * (0.5 * Self::TEXEL);
            let center = center * Self::TEXEL;
            // `right` and `down` follow the texture; right × down points into the box.
            for (normal, right, down, origin) in [
                (Vec3::Y, Vec3::NEG_X, Vec3::NEG_Z, Vec2::new(d, 0.)),
                (Vec3::NEG_Y, Vec3::NEG_X, Vec3::Z, Vec2::new(d + w, 0.)),
                (Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y, Vec2::new(0., d)),
                (Vec3::NEG_Z, Vec3::NEG_X, Vec3::NEG_Y, Vec2::new(d, d)),
                (Vec3::NEG_X, Vec3::Z, Vec3::NEG_Y, Vec2::new(d + w, d)),
                (Vec3::Z, Vec3::X, Vec3::NEG_Y, Vec2::new(2. * d + w, d)),
            ] {
                let base = positions.len() as u16;
                let face = center + normal * half;
                let texels =
                    Vec2::new(right.dot(size).abs(), down.dot(size).abs());
                for uv in [Vec2::ZERO, Vec2::Y, Vec2::ONE, Vec2::X] {
                    let point = face
                        + right * half * (2. * uv.x - 1.)
                        + down * half * (2. * uv.y - 1.);
                    positions.push(point.to_array());
                    normals.push(normal.to_array());
                    uvs.push(
                        ((atlas + origin + uv * texels) / ATLAS).to_array(),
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
