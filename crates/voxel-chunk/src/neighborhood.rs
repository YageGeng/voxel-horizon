//! A chunk plus its 26 neighbours, flattened for meshing.

use std::sync::Arc;

use glam::IVec3;
use voxel_block::BlockId;

use crate::{BiomeTile, Chunk, ChunkPos};

/// An immutable snapshot of a chunk and its neighbours.
#[derive(Clone, Debug)]
pub struct ChunkNeighborhood {
    center: Arc<Chunk>,
    /// Immutable column snapshot, absent for previews or while climate data is in flight.
    pub biomes: Option<Arc<BiomeTile>>,
    /// Neighbours by `(x + 1) + (z + 1) * 3 + (y + 1) * 9`; the centre
    /// slot is unused.
    neighbors: [Option<Arc<Chunk>>; 27],
}

impl ChunkNeighborhood {
    /// Slot of a neighbour offset, if every component is in `-1..=1`.
    fn slot(offset: IVec3) -> Option<usize> {
        let o = offset + IVec3::ONE;
        if o.cmplt(IVec3::ZERO).any() || o.cmpgt(IVec3::splat(2)).any() {
            return None;
        }
        usize::try_from(o.x + o.z * 3 + o.y * 9).ok()
    }

    /// Splits a padded coordinate (-1..=32) into a chunk offset and a local
    /// coordinate.
    fn split(p: i32) -> (i32, u32) {
        let offset = p.div_euclid(32);
        (offset, p.rem_euclid(32).cast_unsigned())
    }

    /// Starts a snapshot with no neighbours (they read as air).
    #[must_use]
    pub fn new(center: Arc<Chunk>) -> Self {
        Self {
            center,
            biomes: None,
            neighbors: Default::default(),
        }
    }

    /// Adds the neighbour at `offset` (each component in `-1..=1`);
    /// other offsets are ignored.
    pub fn insert(&mut self, offset: IVec3, chunk: Arc<Chunk>) {
        if let Some(slot) =
            Self::slot(offset).and_then(|i| self.neighbors.get_mut(i))
        {
            *slot = Some(chunk);
        }
    }

    /// The centre chunk.
    #[must_use]
    pub fn center(&self) -> &Chunk {
        &self.center
    }

    /// The chunk at `offset`; the centre for zero, `None` if missing.
    #[must_use]
    pub fn chunk(&self, offset: IVec3) -> Option<&Chunk> {
        if offset == IVec3::ZERO {
            return Some(&self.center);
        }
        Self::slot(offset).and_then(|i| self.neighbors.get(i)?.as_deref())
    }

    /// Reads a chunk-relative voxel in the snapshot; absent neighbors are open air.
    #[inline]
    pub fn block_at(&self, cell: IVec3) -> BlockId {
        let (pos, local) = ChunkPos::from_world(cell);
        self.chunk(pos.0)
            .map_or(BlockId::AIR, |chunk| chunk.get(local))
    }

    /// Writes the centre and a one-cell border from the neighbours into
    /// `out`; missing neighbours become air.
    pub fn materialize(&self, out: &mut PaddedBlocks) {
        const SIDE: usize = PaddedBlocks::SIDE as usize;
        for (y, plane) in out
            .0
            .as_chunks_mut::<{ SIDE * SIDE }>()
            .0
            .iter_mut()
            .enumerate()
        {
            let (oy, ly) = Self::split(y as i32 - 1);
            let [north, inside @ .., south] = plane.as_chunks_mut::<SIDE>().0
            else {
                continue;
            };
            // The 32 middle rows share three source chunks, including when this
            // entire plane is borrowed from a vertical neighbor.
            for (oz, first_z, rows) in [
                (-1, 31, std::slice::from_mut(north)),
                (0, 0, inside),
                (1, 0, std::slice::from_mut(south)),
            ] {
                let [west, center, east] =
                    [-1, 0, 1].map(|ox| self.chunk(IVec3::new(ox, oy, oz)));
                for (z, [first, middle @ .., last]) in
                    rows.iter_mut().enumerate()
                {
                    let start = (ly as usize * 32 + first_z + z) * 32;
                    *first =
                        west.map_or(BlockId::AIR, |c| c.at_index(start + 31));
                    *last = east.map_or(BlockId::AIR, |c| c.at_index(start));
                    match center {
                        Some(c) => c.copy_row(start, middle),
                        None => middle.fill(BlockId::AIR),
                    }
                }
            }
        }
    }
}

/// The centre chunk plus a one-cell border, indexed `-1..=32` per axis.
#[derive(Clone, Debug)]
pub struct PaddedBlocks(Box<[BlockId; PaddedBlocks::VOLUME]>);

impl Default for PaddedBlocks {
    fn default() -> Self {
        Self::new()
    }
}

impl PaddedBlocks {
    /// Edge length of the padded array (chunk plus one cell border).
    pub const SIDE: i32 = 34;
    /// Cells in the padded array.
    const VOLUME: usize = 34 * 34 * 34;

    /// An all-air array.
    #[must_use]
    pub fn new() -> Self {
        Self(Box::new([BlockId::AIR; PaddedBlocks::VOLUME]))
    }

    /// Flat index of a padded coordinate, if each is in `-1..=32`.
    #[must_use]
    pub fn index(x: i32, y: i32, z: i32) -> Option<usize> {
        let range = -1..PaddedBlocks::SIDE - 1;
        if !(range.contains(&x) && range.contains(&y) && range.contains(&z)) {
            return None;
        }
        usize::try_from(
            (x + 1)
                + (z + 1) * PaddedBlocks::SIDE
                + (y + 1) * PaddedBlocks::SIDE * PaddedBlocks::SIDE,
        )
        .ok()
    }

    /// State at a padded coordinate; air outside `-1..=32`.
    #[must_use]
    pub fn get(&self, x: i32, y: i32, z: i32) -> BlockId {
        Self::index(x, y, z)
            .and_then(|i| self.0.get(i).copied())
            .unwrap_or(BlockId::AIR)
    }

    /// State at a flat index from [`PaddedBlocks::index`]; air when out
    /// of range, so offset arithmetic can never panic.
    #[must_use]
    #[inline]
    pub fn at(&self, index: usize) -> BlockId {
        self.0.get(index).copied().unwrap_or(BlockId::AIR)
    }

    /// Flat index step for moving by `delta` cells (x + z·34 + y·34²).
    #[must_use]
    #[inline]
    pub const fn offset(delta: IVec3) -> isize {
        (delta.x
            + delta.z * PaddedBlocks::SIDE
            + delta.y * PaddedBlocks::SIDE * PaddedBlocks::SIDE)
            as isize
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::IVec3;
    use voxel_block::BlockId;

    use super::*;
    use crate::{Chunk, LocalPos};

    fn with_block(p: LocalPos, id: BlockId) -> Arc<Chunk> {
        let mut c = Chunk::Uniform(BlockId::AIR);
        c.set(p, id);
        Arc::new(c)
    }

    #[test]
    fn materialize_copies_neighbor_border() {
        let mut n =
            ChunkNeighborhood::new(Arc::new(Chunk::Uniform(BlockId(1))));
        n.insert(
            IVec3::X,
            with_block(LocalPos::new(0, 5, 6).unwrap(), BlockId(7)),
        );
        let mut out = PaddedBlocks::new();
        n.materialize(&mut out);
        assert_eq!(out.get(32, 5, 6), BlockId(7));
        assert_eq!(out.get(32, 5, 7), BlockId::AIR);
        assert_eq!(out.get(-1, 0, 0), BlockId::AIR);
        assert_eq!(out.get(0, 0, 0), BlockId(1));
        assert_eq!(out.get(31, 31, 31), BlockId(1));
        assert_eq!(n.center(), &Chunk::Uniform(BlockId(1)));
    }

    /// A mixed center row decodes both members of its last packed pair.
    #[test]
    fn materialize_reads_paletted_center_rows() {
        let n = ChunkNeighborhood::new(with_block(
            LocalPos::new(31, 0, 2).unwrap(),
            BlockId(4),
        ));
        let mut out = PaddedBlocks::new();
        n.materialize(&mut out);
        assert_eq!(out.get(31, 0, 2), BlockId(4));
        assert_eq!(out.get(30, 0, 2), BlockId::AIR);
    }

    #[test]
    fn materialize_copies_corner_neighbor() {
        let mut n =
            ChunkNeighborhood::new(Arc::new(Chunk::Uniform(BlockId::AIR)));
        n.insert(
            IVec3::new(-1, 1, -1),
            with_block(LocalPos::new(31, 0, 31).unwrap(), BlockId(2)),
        );
        let mut out = PaddedBlocks::new();
        n.materialize(&mut out);
        assert_eq!(out.get(-1, 32, -1), BlockId(2));
    }

    #[test]
    fn materialize_overwrites_previous_contents() {
        let mut out = PaddedBlocks::new();
        ChunkNeighborhood::new(Arc::new(Chunk::Uniform(BlockId(3))))
            .materialize(&mut out);
        ChunkNeighborhood::new(Arc::new(Chunk::Uniform(BlockId::AIR)))
            .materialize(&mut out);
        assert_eq!(out.get(10, 10, 10), BlockId::AIR);
    }

    #[test]
    fn flat_index_and_offsets_agree_with_coordinates() {
        let n = ChunkNeighborhood::new(with_block(
            LocalPos::new(4, 5, 6).unwrap(),
            BlockId(9),
        ));
        let mut out = PaddedBlocks::new();
        n.materialize(&mut out);
        let at = PaddedBlocks::index(3, 5, 6).unwrap();
        let east = at.wrapping_add_signed(PaddedBlocks::offset(IVec3::X));
        assert_eq!(out.at(east), BlockId(9));
        let below = PaddedBlocks::index(4, 6, 6)
            .unwrap()
            .wrapping_add_signed(PaddedBlocks::offset(IVec3::NEG_Y));
        assert_eq!(out.at(below), BlockId(9));
        assert_eq!(out.at(usize::MAX), BlockId::AIR);
    }

    #[test]
    fn padded_out_of_range_is_air() {
        let out = PaddedBlocks::new();
        assert_eq!(out.get(-2, 0, 0), BlockId::AIR);
        assert_eq!(out.get(0, 33, 0), BlockId::AIR);
    }

    /// The entire padded volume agrees with independently sampled paletted and dense neighbors.
    #[test]
    fn materialization_preserves_every_axis_across_mixed_storage() {
        let sample = |chunk: IVec3, local: IVec3| {
            // Both local palettes mix IDs sharing a low byte; the third plane really exceeds 256.
            let (distinct, stride) = match chunk.z {
                -1 => (257, 128),
                0 => (13, 256),
                _ => (17, 256),
            };
            let value =
                (local.x + 3 * local.y + 5 * local.z).rem_euclid(distinct);
            let key = chunk.x + 1 + 3 * (chunk.y + 1) + 9 * (chunk.z + 1);
            BlockId(u16::try_from(key + stride * value).unwrap())
        };
        let build =
            |chunk| Arc::new(Chunk::from_fn(|p| sample(chunk, p.as_ivec3())));
        let mut neighborhood = ChunkNeighborhood::new(build(IVec3::ZERO));
        for (offset, _) in crate::ChunkPos::default().neighbors() {
            neighborhood.insert(offset, build(offset));
        }
        let mut out = PaddedBlocks::new();
        neighborhood.materialize(&mut out);
        for y in -1..=32 {
            for z in -1..=32 {
                for x in -1..=32 {
                    let cell = IVec3::new(x, y, z);
                    let size = IVec3::splat(32);
                    assert_eq!(
                        out.get(x, y, z),
                        sample(cell.div_euclid(size), cell.rem_euclid(size))
                    );
                }
            }
        }
    }
}
