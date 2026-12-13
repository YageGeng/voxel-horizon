//! Block state identifiers.

/// A block state id; `0` is air. All states of one block are contiguous.
// Explicit cell edits carry a typed state ID on the wire.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct BlockId(pub u16);

impl BlockId {
    /// The empty cell.
    pub const AIR: BlockId = BlockId(0);
}
