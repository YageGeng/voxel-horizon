//! Sparse silhouettes for display outside the editable chunk subscription.
use crate::{Chunk, LocalPos};
use glam::IVec3;
use serde::{Deserialize, Serialize};
use voxel_block::{BlockId, BlockRegistry};

/// Eight occupancy bits share a representative material or lamp color.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub struct LandmarkMask {
    pub bits: u8,
    pub state: BlockId,
}

/// A two-block cube in X/Z/Y storage order. Empty cubes are omitted.
/// Separate masks keep windows open and non-solid torches visible.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub struct LandmarkCell {
    pub index: u16,
    pub solids: LandmarkMask,
    pub lights: LandmarkMask,
}

impl LocalPos {
    /// Split a local address into its 16³ cube index and one of eight subcells.
    pub fn landmark_address(self) -> (u16, u8) {
        let p = self.as_ivec3().as_uvec3();
        let cube = p / 2;
        let index = cube.x + 16 * cube.z + 256 * cube.y;
        let bit = (p.x & 1) + 2 * (p.z & 1) + 4 * (p.y & 1);
        (index as u16, 1 << bit)
    }
}

impl LandmarkCell {
    pub const COUNT: usize = Chunk::VOLUME / 8;

    /// Enumerate structural blocks, including solid light sources for face culling.
    pub fn solid_positions(self) -> impl Iterator<Item = IVec3> {
        self.positions(self.solids.bits)
    }

    /// Enumerate emitting blocks independently of whether they also form a wall.
    pub fn light_positions(self) -> impl Iterator<Item = IVec3> {
        self.positions(self.lights.bits)
    }

    /// Enumerate only set bits, retaining individual block coordinates on thin silhouettes.
    fn positions(self, mut bits: u8) -> impl Iterator<Item = IVec3> {
        let i = i32::from(self.index);
        let base = IVec3::new(i % 16, i / 256, (i / 16) % 16) * 2;
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let bit = bits.trailing_zeros() as i32;
            bits &= bits - 1;
            Some(base + IVec3::new(bit & 1, bit / 4, (bit / 2) & 1))
        })
    }

    /// Check the pack-specific part of an already decoded replacement.
    /// The codec verifies position, order, length and masks for both transports.
    #[must_use]
    pub fn valid_for(blocks: &BlockRegistry, cells: &[Self]) -> bool {
        cells.iter().all(|c| {
            usize::from(c.solids.state.0) < blocks.state_count()
                && usize::from(c.lights.state.0) < blocks.state_count()
                && (c.solids.bits == 0 || blocks.state(c.solids.state).solid)
                && (c.lights.bits == 0
                    || blocks.emissions().level(c.lights.state) != 0)
        })
    }

    /// Reject aliases and malformed masks before applying a complete replacement.
    pub fn valid_slice(cells: &[Self]) -> bool {
        cells.len() <= Self::COUNT
            && cells
                .windows(2)
                .all(|pair| matches!(pair, [a, b] if a.index < b.index))
            && cells.iter().all(|c| {
                usize::from(c.index) < Self::COUNT
                    && (c.solids.bits | c.lights.bits) != 0
                    && [c.solids, c.lights]
                        .iter()
                        .all(|m| (m.bits == 0) == (m.state == BlockId::AIR))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every local voxel round-trips through the sparse representation, including high corners.
    #[test]
    fn landmark_addresses_preserve_every_bit() {
        for i in 0..Chunk::VOLUME {
            let local = LocalPos::from_index(i).unwrap();
            let (index, bits) = local.landmark_address();
            let cell = LandmarkCell {
                index,
                solids: LandmarkMask {
                    bits,
                    state: BlockId(7),
                },
                lights: LandmarkMask::default(),
            };
            assert!(LandmarkCell::valid_slice(&[cell]));
            assert!(cell.solid_positions().eq([local.as_ivec3()]));
            assert!(cell.light_positions().next().is_none());
            let lit = LandmarkCell {
                lights: cell.solids,
                ..cell
            };
            assert!(lit.light_positions().eq([local.as_ivec3()]));
        }
    }
}
