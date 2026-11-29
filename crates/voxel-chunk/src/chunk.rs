//! Block storage of one chunk.

use voxel_block::BlockId;

use crate::LocalPos;

/// Blocks of a 32³ chunk.
///
/// ponytail: no palette and no shrinking back to `Uniform`; add a
/// palette when resident chunk memory becomes the bottleneck.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Chunk {
    /// Every cell holds the same state (air or solid rock chunks).
    Uniform(BlockId),
    /// One state per cell, indexed by [`LocalPos::index`].
    Dense(Box<[BlockId; Chunk::VOLUME]>),
}

impl Chunk {
    /// Edge length of a cubic chunk in blocks.
    pub const SIZE: i32 = 32;
    /// Number of cells in a chunk.
    pub const VOLUME: usize = 32 * 32 * 32;

    /// State at `p`.
    #[must_use]
    pub fn get(&self, p: LocalPos) -> BlockId {
        match self {
            Chunk::Uniform(id) => *id,
            Chunk::Dense(cells) => {
                cells.get(p.index()).copied().unwrap_or(BlockId::AIR)
            }
        }
    }

    /// Writes `id` at `p` and returns the previous state, expanding a
    /// uniform chunk on its first differing write.
    pub fn set(&mut self, p: LocalPos, id: BlockId) -> BlockId {
        if let Chunk::Uniform(current) = *self {
            if current == id {
                return current;
            }
            *self = Chunk::Dense(Box::new([current; Chunk::VOLUME]));
        }
        match self {
            Chunk::Dense(cells) => cells
                .get_mut(p.index())
                .map_or(BlockId::AIR, |cell| std::mem::replace(cell, id)),
            Chunk::Uniform(current) => *current,
        }
    }

    /// The single state of a uniform chunk.
    #[must_use]
    pub fn uniform(&self) -> Option<BlockId> {
        match self {
            Chunk::Uniform(id) => Some(*id),
            Chunk::Dense(_) => None,
        }
    }

    /// Builds a chunk cell by cell; returns `Uniform` when every cell is
    /// equal.
    pub fn from_fn(mut f: impl FnMut(LocalPos) -> BlockId) -> Chunk {
        let mut cells = Vec::with_capacity(Chunk::VOLUME);
        // Loop order matches LocalPos::index so the vector fills in order.
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    let p = LocalPos::new(x, y, z).unwrap_or_default();
                    cells.push(f(p));
                }
            }
        }
        match cells.first().copied() {
            Some(first) if cells.iter().all(|c| *c == first) => {
                Chunk::Uniform(first)
            }
            _ => cells
                .into_boxed_slice()
                .try_into()
                .map_or(Chunk::Uniform(BlockId::AIR), Chunk::Dense),
        }
    }

    /// Copies the 32-cell x row at (`y`, `z`) into `out` (length 32).
    pub(crate) fn copy_row(&self, y: usize, z: usize, out: &mut [BlockId]) {
        match self {
            Chunk::Uniform(id) => out.fill(*id),
            Chunk::Dense(cells) => {
                let start = z * 32 + y * 1024;
                match cells.get(start..start + 32) {
                    Some(row) if row.len() == out.len() => {
                        out.copy_from_slice(row);
                    }
                    _ => out.fill(BlockId::AIR),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::LocalPos;
    use voxel_block::BlockId;

    #[test]
    fn uniform_expands_on_first_different_write() {
        let mut c = Chunk::Uniform(BlockId::AIR);
        let p = LocalPos::new(1, 2, 3).unwrap();
        assert_eq!(c.set(p, BlockId(5)), BlockId::AIR);
        assert!(matches!(c, Chunk::Dense(_)));
        assert_eq!(c.get(p), BlockId(5));
        assert_eq!(c.get(LocalPos::new(0, 0, 0).unwrap()), BlockId::AIR);
    }

    #[test]
    fn writing_same_value_keeps_uniform() {
        let mut c = Chunk::Uniform(BlockId(3));
        assert_eq!(
            c.set(LocalPos::new(4, 4, 4).unwrap(), BlockId(3)),
            BlockId(3)
        );
        assert_eq!(c.uniform(), Some(BlockId(3)));
    }

    #[test]
    fn make_mut_does_not_affect_snapshot() {
        let origin = LocalPos::new(0, 0, 0).unwrap();
        let mut a = Arc::new(Chunk::Uniform(BlockId(1)));
        let snap = Arc::clone(&a);
        Arc::make_mut(&mut a).set(origin, BlockId(2));
        assert_eq!(snap.get(origin), BlockId(1));
        assert_eq!(a.get(origin), BlockId(2));
    }

    #[test]
    fn from_fn_collapses_to_uniform() {
        assert_eq!(Chunk::from_fn(|_| BlockId(9)), Chunk::Uniform(BlockId(9)));
        let c = Chunk::from_fn(|p| {
            if p.as_ivec3().y < 16 {
                BlockId(1)
            } else {
                BlockId::AIR
            }
        });
        assert_eq!(c.get(LocalPos::new(3, 15, 7).unwrap()), BlockId(1));
        assert_eq!(c.get(LocalPos::new(3, 16, 7).unwrap()), BlockId::AIR);
    }
}
