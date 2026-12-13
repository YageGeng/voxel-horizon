//! Greedy merging of full faces into tiled quads.

use std::collections::HashMap;

use glam::{IVec3, UVec3, Vec3};
use voxel_block::{Face, FacePaint, TileKey};

use crate::MeshBuffers;

/// Complete merge key for a solid face with uniform AO.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
struct MaskCell {
    /// Bits 0–14 hold the texture layer, 15 the cutout render layer, 16–25 the two light
    /// channels and AO, and 26–31 orientation.
    geometry: u32,
    paint: FacePaint,
    // Two source colors must never share one greedy rectangle.
    rgb: Option<[u8; 3]>,
}

impl MaskCell {
    /// Bit marking faces that belong to the alpha-tested cutout mesh.
    const CUTOUT: u32 = 1 << 15;

    /// Packs a face once; the greedy scan compares the complete key, so
    /// opaque and cutout faces never merge into one quad.
    fn new(
        tile: TileKey,
        shade: u16,
        cutout: bool,
        rgb: Option<[u8; 3]>,
    ) -> Self {
        Self {
            geometry: u32::from(tile.layer & FaceMask::MAX_LAYER)
                | if cutout { Self::CUTOUT } else { 0 }
                | (u32::from(shade) << 16)
                | (u32::from(tile.orientation) << 26),
            paint: tile.paint,
            rgb,
        }
    }

    /// Restores the full-face data needed to emit the merged quad.
    fn tile(self, side: Face) -> TileKey {
        TileKey::builder()
            .side(side)
            .orientation((self.geometry >> 26) as u8)
            .layer(self.geometry as u16 & FaceMask::MAX_LAYER)
            .paint(self.paint)
            .build()
    }

    /// Whether the merged quad belongs to the cutout mesh.
    fn cutout(self) -> bool {
        self.geometry & Self::CUTOUT != 0
    }

    /// Packed sky light, block light and uniform corner AO of the face.
    fn shade(self) -> u16 {
        ((self.geometry >> 16) & 0x3ff) as u16
    }
}

/// Per-build palette for the exceptional keys that cannot fit a plain geometry word.
#[derive(Default)]
struct PaintedTiles {
    codes: HashMap<MaskCell, u32>,
    keys: Vec<MaskCell>,
}

impl PaintedTiles {
    // A valid tile starts at two distinct corners, so its six-bit orientation is never zero.
    // Reserve zero for empty and the remaining zero-orientation words for one-based palette indices.
    const FIRST_TILE: u32 = 1 << 26;

    /// Leaves plain tiles inline; only painted keys allocate a reusable palette entry.
    fn encode(&mut self, key: MaskCell) -> u32 {
        if key.paint == FacePaint::default() && key.rgb.is_none() {
            return key.geometry;
        }
        *self.codes.entry(key).or_insert_with(|| {
            // There are at most six eligible tiles per cell in one chunk.
            let code = 1 + self.keys.len() as u32;
            self.keys.push(key);
            code
        })
    }

    /// Recovers the complete key immediately before emitting a rectangle.
    fn decode(&self, code: u32) -> MaskCell {
        if code >= Self::FIRST_TILE {
            MaskCell {
                geometry: code,
                paint: FacePaint::default(),
                rgb: None,
            }
        } else {
            self.keys
                .get(code.saturating_sub(1) as usize)
                .copied()
                .unwrap_or_default()
        }
    }
}

/// Full solid faces recorded during a chunk build: one 32x32 mask per
/// side and slice (6 x 32^3 cells, 768 KiB), reused per worker thread.
///
/// Translucent faces are never recorded: each keeps its own centre so
/// back-to-front sorting stays per face.
pub(crate) struct FaceMask {
    /// Packed geometry words or painted palette codes, indexed by [`FaceMask::index`].
    cells: Box<[u32]>,
    painted: PaintedTiles,
    /// Per side, bit `d` set when slice `d` holds a face; lets merging and
    /// clearing skip empty slices.
    slices: [u32; 6],
}

impl Default for FaceMask {
    fn default() -> Self {
        FaceMask {
            cells: vec![0; 6 * FaceMask::SIDE].into_boxed_slice(),
            painted: PaintedTiles::default(),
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
    /// Highest texture layer a merge key can store; faces on later layers are emitted unmerged.
    pub(crate) const MAX_LAYER: u16 = 0x7fff;
    /// Cells along one edge of a chunk.
    const EDGE: usize = 32;
    /// Cells per slice.
    const SLICE: usize = FaceMask::EDGE * FaceMask::EDGE;
    /// Cells per side.
    const SIDE: usize = FaceMask::SLICE * FaceMask::EDGE;

    /// Clears cells left behind by a build that panicked before merging;
    /// a normal merge already leaves the mask empty.
    pub(crate) fn begin(&mut self) {
        self.painted.codes.clear();
        self.painted.keys.clear();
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

    /// Records a full solid face whose four corners share both light levels and AO.
    /// `cutout` selects the alpha-tested mesh for the merged quad.
    pub(crate) fn insert(
        &mut self,
        cell: IVec3,
        tile: TileKey,
        shade: u16,
        cutout: bool,
        rgb: Option<[u8; 3]>,
    ) {
        let [d, a, b] = tile.side.plane(cell.as_uvec3());
        let index = FaceMask::index(tile.side, d, a, b);
        if let (Some(slot), Some(bits)) = (
            self.cells.get_mut(index),
            self.slices.get_mut(tile.side.index()),
        ) {
            *slot =
                self.painted.encode(MaskCell::new(tile, shade, cutout, rgb));
            *bits |= 1 << d;
        }
    }

    /// Greedy-merges every recorded face into `solid` or `cutout`, one quad
    /// per maximal rectangle of equal cells, leaving the mask empty.
    pub(crate) fn merge_into(
        &mut self,
        solid: &mut MeshBuffers,
        cutout: &mut MeshBuffers,
    ) {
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
                        cutout: &mut *cutout,
                    }
                    .merge(slice, &self.painted);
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
    /// Buffer receiving merged opaque quads.
    solid: &'a mut MeshBuffers,
    /// Buffer receiving merged alpha-tested quads.
    cutout: &'a mut MeshBuffers,
}

impl SliceMerger<'_> {
    /// Grows each run along `a`, then extends it along `b` while whole
    /// rows match; every merged cell is cleared.
    fn merge(mut self, slice: &mut [u32], painted: &PaintedTiles) {
        let edge = FaceMask::EDGE;
        for b in 0..edge {
            let mut a = 0;
            while a < edge {
                let key = slice.get(b * edge + a).copied().unwrap_or_default();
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
                self.emit([a, b], [w, h], painted.decode(key));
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
        let target = if cell.cutout() {
            &mut *self.cutout
        } else {
            &mut *self.solid
        };
        target.push_tile(origin, cell.tile(self.side), extent, cell.shade());
        if let Some(rgb) = cell.rgb {
            target.color_last_quad(rgb);
        }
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

    /// The public palette handle alone must survive the greedy fast path.
    #[test]
    fn palette_handle_is_the_complete_paint_key() {
        let mut palette = voxel_block::PaintPalette::default();
        let paint: FacePaint = palette
            .intern(voxel_block::Paint {
                tint: [1, 2, 3],
                shade: false,
                biome: None,
            })
            .unwrap();
        let mut tile = up_tile();
        tile.paint = paint;
        let cell = MaskCell::new(tile, 3, false, None);
        let mut paints = PaintedTiles::default();
        let encoded = paints.encode(cell);
        assert_ne!(paint.index(), 0);
        assert_eq!(
            paints.decode(encoded).tile(tile.side).paint.index(),
            paint.index()
        );
    }

    /// Matching paint merges; a lighting or tint boundary starts a separate quad.
    #[test]
    fn greedy_merge_keeps_paint_boundaries_and_palette_indices() {
        let mut palette = voxel_block::PaintPalette::default();
        let tint = voxel_block::Paint {
            tint: [90, 180, 24],
            shade: true,
            biome: None,
        };
        let mut mask = FaceMask::default();
        let mut tile = up_tile();
        mask.insert(IVec3::ZERO, tile, 3, false, None);
        tile.paint = palette.intern(tint).unwrap();
        mask.insert(IVec3::X, tile, 3, false, None);
        mask.insert(IVec3::X * 2, tile, 3, false, None);
        tile.paint = palette
            .intern(voxel_block::Paint {
                shade: false,
                ..tint
            })
            .unwrap();
        mask.insert(IVec3::X * 3, tile, 3, false, None);
        let mut mesh = MeshBuffers::default();
        mask.merge_into(&mut mesh, &mut MeshBuffers::default());
        assert_eq!(mesh.quad_count(), 3);
        let paints = mesh
            .vertices()
            .iter()
            .map(|&words| crate::PackedVertex::from(words).paint)
            .collect::<Vec<_>>()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|quad| {
                assert!(quad.iter().all(|c| *c == quad[0]));
                quad[0]
            })
            .collect::<Vec<_>>();
        assert_eq!(paints, [0, 1, 2]);
    }

    /// One bit of source color must split a rectangle and survive packing across word boundaries.
    #[test]
    fn full_rgb_drives_merge_boundaries() {
        let mut mask = FaceMask::default();
        for (x, r) in [17, 17, 18].into_iter().enumerate() {
            mask.insert(
                IVec3::X * x as i32,
                up_tile(),
                3,
                false,
                Some([r, 123, 201]),
            );
        }
        let mut mesh = MeshBuffers::default();
        mask.merge_into(&mut mesh, &mut MeshBuffers::default());
        assert_eq!(mesh.quad_count(), 2);
        for (quad, r) in mesh.vertices().as_chunks::<4>().0.iter().zip([17, 18])
        {
            for &[_, y, z, w] in quad {
                assert_ne!(w >> 31, 0);
                assert_eq!(
                    ((y >> 28) | (z << 4)) & 0xffffff,
                    u32::from_le_bytes([r, 123, 201, 0])
                );
            }
        }
    }

    /// A mask left dirty by a panicked build is empty after `begin`.
    #[test]
    fn begin_clears_cells_left_by_a_panicked_build() {
        let mut mask = FaceMask::default();
        // A build that recorded a face and then panicked before merging.
        mask.insert(IVec3::ZERO, up_tile(), 3, false, None);
        mask.begin();
        let mut solid = MeshBuffers::default();
        mask.merge_into(&mut solid, &mut MeshBuffers::default());
        assert!(solid.is_empty());
    }

    /// Merging consumes every recorded face.
    #[test]
    fn merge_leaves_the_mask_empty() {
        let mut mask = FaceMask::default();
        for x in 0..4 {
            for z in 0..4 {
                mask.insert(IVec3::new(x, 5, z), up_tile(), 3, false, None);
            }
        }
        let mut solid = MeshBuffers::default();
        mask.merge_into(&mut solid, &mut MeshBuffers::default());
        assert_eq!(solid.quad_count(), 1);
        let mut again = MeshBuffers::default();
        mask.merge_into(&mut again, &mut MeshBuffers::default());
        assert!(again.is_empty());
    }
}
