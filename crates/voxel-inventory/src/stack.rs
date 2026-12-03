use crate::Item;

/// A nonempty stack as stored in a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub item: Item,
    pub count: u8,
}

impl ItemStack {
    /// A world or container stack holds between one and its item's slot limit of a real item.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.item.id() != 0
            && self.count > 0
            && self.count <= self.item.max_stack_size()
    }

    /// Whether no further item of this kind fits on this stack.
    #[must_use]
    pub const fn is_full(self) -> bool {
        self.count >= self.item.max_stack_size()
    }

    /// Items that still fit on this stack.
    #[must_use]
    pub const fn room(self) -> u8 {
        self.item.max_stack_size().saturating_sub(self.count)
    }

    /// Fills this compatible stack and leaves any surplus in the source.
    pub fn merge(&mut self, source: &mut Self) {
        if self.item == source.item {
            let moved = source.count.min(self.room());
            self.count += moved;
            source.count -= moved;
        }
    }
}
