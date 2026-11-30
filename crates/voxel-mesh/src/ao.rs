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
        // Each tangential side sample belongs to two corners of a full quad.
        // Load the four side cells once; a diagonal matters only for open corners.
        let at = |offset| self.occludes(outside.wrapping_add_signed(offset));
        let (da, db) = (PaddedBlocks::offset(a), PaddedBlocks::offset(b));
        let (negative_a, positive_a) = (at(-da), at(da));
        let (negative_b, positive_b) = (at(-db), at(db));
        corners.map(|corner| {
            let delta = corner - center;
            let toward_a = delta.dot(a.as_vec3()) > 0.0;
            let toward_b = delta.dot(b.as_vec3()) > 0.0;
            let side_a = if toward_a { positive_a } else { negative_a };
            let side_b = if toward_b { positive_b } else { negative_b };
            if side_a && side_b {
                0
            } else {
                let diagonal = (if toward_a { da } else { -da })
                    + (if toward_b { db } else { -db });
                3 - u8::from(side_a) - u8::from(side_b) - u8::from(at(diagonal))
            }
        })
    }
}
