//! Greedy merging of full faces into tiled quads.

use glam::{IVec3, UVec3, Vec3};
use voxel_block::{Face, TileKey};

use crate::MeshBuffers;

/// One recorded face, packed into a `u32`; 0 means empty.
///
/// Bits 0-15 texture layer, 16-21 orientation, 22-23 AO level,
/// 24 present.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MaskCell(u32);

impl MaskCell {
    /// Bit offset of the orientation.
    const ORIENTATION_SHIFT: u32 = 16;
    /// Bit offset of the AO level.
    const AO_SHIFT: u32 = 22;
    /// Set on every recorded face, so no face packs to 0.
    const PRESENT: u32 = 1 << 24;

    /// Packs a face; faces merge only when their cells are equal.
    fn new(tile: TileKey, ao: u8) -> MaskCell {
        let layer = u32::from(tile.layer);
        let orientation = u32::from(tile.orientation & 0x3f);
        let ao = u32::from(ao & 3);
        MaskCell(
            layer
                | (orientation << MaskCell::ORIENTATION_SHIFT)
                | (ao << MaskCell::AO_SHIFT)
                | MaskCell::PRESENT,
        )
    }

    /// The face's key, given the side its mask belongs to.
    fn tile(self, side: Face) -> TileKey {
        TileKey {
            side,
            orientation: ((self.0 >> MaskCell::ORIENTATION_SHIFT) & 0x3f) as u8,
            layer: (self.0 & 0xffff) as u16,
        }
    }

    /// Uniform AO level of the face.
    fn ao(self) -> u8 {
        ((self.0 >> MaskCell::AO_SHIFT) & 3) as u8
    }
}

/// Full solid faces recorded during a chunk build: one 32x32 mask per
/// side and slice (6 x 32^3 cells, ~768 KB), reused per worker thread.
///
/// Translucent faces are never recorded: each keeps its own centre so
/// back-to-front sorting stays per face.
pub(crate) struct FaceMask {
    /// Packed [`MaskCell`]s, indexed by [`FaceMask::index`].
    cells: Box<[u32]>,
    /// Per side, bit `d` set when slice `d` holds a face; lets merging and
    /// clearing skip empty slices.
    slices: [u32; 6],
}

impl Default for FaceMask {
    fn default() -> Self {
        FaceMask {
            cells: vec![0; 6 * FaceMask::SIDE].into_boxed_slice(),
            slices: [0; 6],
        }
    }
}

impl std::fmt::Debug for FaceMask {
    /// Shows only which slices hold faces; the cells are ~196k integers.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaceMask")
            .field("slices", &self.slices)
            .finish_non_exhaustive()
    }
}

impl FaceMask {
    /// Cells along one edge of a chunk.
    const EDGE: usize = 32;
    /// Cells per slice.
    const SLICE: usize = FaceMask::EDGE * FaceMask::EDGE;
    /// Cells per side.
    const SIDE: usize = FaceMask::SLICE * FaceMask::EDGE;

    /// Clears cells left behind by a build that panicked before merging;
    /// a normal merge already leaves the mask empty.
    pub(crate) fn begin(&mut self) {
        for (side, bits) in self.slices.iter_mut().enumerate() {
            let mut used = std::mem::take(bits);
            while used != 0 {
                let start = side * FaceMask::SIDE
                    + used.trailing_zeros() as usize * FaceMask::SLICE;
                used &= used - 1;
                if let Some(slice) =
                    self.cells.get_mut(start..start + FaceMask::SLICE)
                {
                    slice.fill(0);
                }
            }
        }
    }

    /// Records the full solid face `tile` of chunk cell `cell` with
    /// uniform AO level `ao`.
    pub(crate) fn insert(&mut self, cell: IVec3, tile: TileKey, ao: u8) {
        let [d, a, b] = tile.side.plane(cell.as_uvec3());
        let index = FaceMask::index(tile.side, d, a, b);
        if let (Some(slot), Some(bits)) = (
            self.cells.get_mut(index),
            self.slices.get_mut(tile.side.index()),
        ) {
            *slot = MaskCell::new(tile, ao).0;
            *bits |= 1 << d;
        }
    }

    /// Greedy-merges every recorded face into `solid`, one quad per
    /// maximal rectangle of equal cells, leaving the mask empty.
    pub(crate) fn merge_into(&mut self, solid: &mut MeshBuffers) {
        for side in Face::ALL {
            let Some(bits) = self.slices.get_mut(side.index()) else {
                continue;
            };
            let mut used = std::mem::take(bits);
            while used != 0 {
                let d = used.trailing_zeros() as usize;
                used &= used - 1;
                let start = FaceMask::index(side, d, 0, 0);
                if let Some(slice) =
                    self.cells.get_mut(start..start + FaceMask::SLICE)
                {
                    SliceMerger {
                        side,
                        d,
                        solid: &mut *solid,
                    }
                    .merge(slice);
                }
            }
        }
    }

    /// Flat index of plane coordinates `[d, a, b]` of `side`.
    fn index(side: Face, d: usize, a: usize, b: usize) -> usize {
        side.index() * FaceMask::SIDE
            + d * FaceMask::SLICE
            + b * FaceMask::EDGE
            + a
    }
}

/// Merges one 32x32 slice of a side's mask into tiled quads.
struct SliceMerger<'a> {
    /// Side the slice belongs to.
    side: Face,
    /// Position of the slice along the side's normal axis.
    d: usize,
    /// Buffer receiving the merged quads.
    solid: &'a mut MeshBuffers,
}

impl SliceMerger<'_> {
    /// Grows each run along `a`, then extends it along `b` while whole
    /// rows match; every merged cell is cleared.
    fn merge(mut self, slice: &mut [u32]) {
        let edge = FaceMask::EDGE;
        for b in 0..edge {
            let mut a = 0;
            while a < edge {
                let key = slice.get(b * edge + a).copied().unwrap_or(0);
                if key == 0 {
                    a += 1;
                    continue;
                }
                let same = |a: usize, b: usize| {
                    slice.get(b * edge + a).copied() == Some(key)
                };
                let w = 1 + (a + 1..edge).take_while(|&x| same(x, b)).count();
                let h = 1
                    + (b + 1..edge)
                        .take_while(|&y| (a..a + w).all(|x| same(x, y)))
                        .count();
                for y in b..b + h {
                    if let Some(row) =
                        slice.get_mut(y * edge + a..y * edge + a + w)
                    {
                        row.fill(0);
                    }
                }
                self.emit([a, b], [w, h], MaskCell(key));
                a += w;
            }
        }
    }

    /// Emits the merged rectangle at plane coordinates `[a, b]` with size
    /// `[w, h]`.
    fn emit(&mut self, [a, b]: [usize; 2], [w, h]: [usize; 2], cell: MaskCell) {
        let [n, ax, bx] = self.side.mask_axes();
        let mut origin = Vec3::ZERO;
        let mut extent = Vec3::ONE;
        origin[n] = self.d as f32;
        origin[ax] = a as f32;
        origin[bx] = b as f32;
        extent[ax] = w as f32;
        extent[bx] = h as f32;
        self.solid
            .push_tile(origin, cell.tile(self.side), extent, cell.ao());
    }
}

/// How a side's faces are laid out in its masks.
trait MaskAxes {
    /// Axis indices `[normal, a, b]`; `a` and `b` are the other two axes
    /// in x, y, z order.
    fn mask_axes(self) -> [usize; 3];

    /// Plane coordinates `[d, a, b]` of chunk cell `cell`.
    fn plane(self, cell: UVec3) -> [usize; 3];
}

impl MaskAxes for Face {
    fn mask_axes(self) -> [usize; 3] {
        match self {
            Face::Up | Face::Down => [1, 0, 2],
            Face::North | Face::South => [2, 0, 1],
            Face::East | Face::West => [0, 1, 2],
        }
    }

    fn plane(self, cell: UVec3) -> [usize; 3] {
        self.mask_axes().map(|axis| cell[axis] as usize)
    }
}

#[cfg(test)]
mod tests {
    use glam::{IVec3, Vec3};
    use voxel_block::{Face, TileKey};

    use super::*;

    /// Plain up face (r = +X, u = -Z) on texture layer 0.
    fn up_tile() -> TileKey {
        TileKey::new(
            Face::Up,
            &[
                Vec3::new(0., 1., 1.),
                Vec3::new(1., 1., 1.),
                Vec3::new(1., 1., 0.),
                Vec3::new(0., 1., 0.),
            ],
            0,
        )
    }

    /// A mask left dirty by a panicked build is empty after `begin`.
    #[test]
    fn begin_clears_cells_left_by_a_panicked_build() {
        let mut mask = FaceMask::default();
        // A build that recorded a face and then panicked before merging.
        mask.insert(IVec3::ZERO, up_tile(), 3);
        mask.begin();
        let mut solid = MeshBuffers::default();
        mask.merge_into(&mut solid);
        assert!(solid.is_empty());
    }

    /// Merging consumes every recorded face.
    #[test]
    fn merge_leaves_the_mask_empty() {
        let mut mask = FaceMask::default();
        for x in 0..4 {
            for z in 0..4 {
                mask.insert(IVec3::new(x, 5, z), up_tile(), 3);
            }
        }
        let mut solid = MeshBuffers::default();
        mask.merge_into(&mut solid);
        assert_eq!(solid.quad_count(), 1);
        let mut again = MeshBuffers::default();
        mask.merge_into(&mut again);
        assert!(again.is_empty());
    }
}
