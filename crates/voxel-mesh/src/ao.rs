//! Per-vertex ambient occlusion for faces on the cell boundary.

use glam::{IVec3, Vec3};
use voxel_block::{BlockRegistry, Face};
use voxel_chunk::PaddedBlocks;

/// Samples occluders around a face from a padded block snapshot.
pub(crate) struct AoSampler<'a> {
    pub(crate) registry: &'a BlockRegistry,
    pub(crate) blocks: &'a PaddedBlocks,
}

impl AoSampler<'_> {
    /// Whether the cell at flat padded index `index` darkens corners.
    #[inline]
    fn occludes(&self, index: usize) -> bool {
        self.registry
            .state(self.blocks.at(index))
            .is_full_occluder()
    }

    /// AO level of each corner of `face` of the block at flat padded
    /// index `index`.
    ///
    /// Each corner samples two side cells and the diagonal cell in the
    /// layer just outside the face. Which side a corner leans to is
    /// decided relative to the face centre, so partial faces such as
    /// slab sides lean correctly and any corner order or rotation works.
    pub(crate) fn levels(
        &self,
        index: usize,
        face: Face,
        corners: &[Vec3; 4],
    ) -> [u8; 4] {
        let (a, b) = match face {
            Face::Up | Face::Down => (IVec3::X, IVec3::Z),
            Face::North | Face::South => (IVec3::X, IVec3::Y),
            Face::East | Face::West => (IVec3::Z, IVec3::Y),
        };
        let center = corners.iter().copied().sum::<Vec3>() / 4.0;
        let outside =
            index.wrapping_add_signed(PaddedBlocks::offset(face.normal()));
        corners.map(|corner| {
            let lean = |axis: IVec3| {
                let along = (corner - center).dot(axis.as_vec3());
                if along > 0.0 { axis } else { -axis }
            };
            let (da, db) = (lean(a), lean(b));
            let at = |d: IVec3| {
                self.occludes(
                    outside.wrapping_add_signed(PaddedBlocks::offset(d)),
                )
            };
            let (side_a, side_b, diagonal) = (at(da), at(db), at(da + db));
            if side_a && side_b {
                0
            } else {
                3 - u8::from(side_a) - u8::from(side_b) - u8::from(diagonal)
            }
        })
    }
}
