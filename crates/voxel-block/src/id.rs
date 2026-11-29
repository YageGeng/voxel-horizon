//! Block state identifiers.

/// A block state id; `0` is air. All states of one block are contiguous.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BlockId(pub u16);

impl BlockId {
    /// The empty cell.
    pub const AIR: BlockId = BlockId(0);
}
