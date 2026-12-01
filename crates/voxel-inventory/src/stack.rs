/// A nonempty stack as stored in a container, keyed by block kind rather than placed state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub block: u16,
    pub count: u8,
}

impl ItemStack {
    /// Maximum number of items that fit in one slot.
    pub const LIMIT: u8 = 64;

    /// A world or container stack represents between one and 64 non-air items.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.block != 0 && self.count > 0 && self.count <= Self::LIMIT
    }

    /// Fills this compatible stack and leaves any surplus in the source.
    pub fn merge(&mut self, source: &mut Self) {
        if self.block == source.block {
            let moved =
                source.count.min(Self::LIMIT.saturating_sub(self.count));
            self.count += moved;
            source.count -= moved;
        }
    }
}
