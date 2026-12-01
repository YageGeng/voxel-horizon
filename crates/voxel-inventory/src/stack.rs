/// A nonempty stack as stored in a container, keyed by block kind rather than placed state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub block: u16,
    pub count: u8,
}

impl ItemStack {
    /// Maximum number of items that fit in one slot.
    pub const LIMIT: u8 = 64;
}
