use crate::stack::ItemStack;

/// Quantity taken from a stack: one item or all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferAmount {
    One,
    Stack,
}

impl TransferAmount {
    /// Returns the exact stack that would leave an unobstructed source.
    #[must_use]
    pub const fn portion(self, stack: ItemStack) -> ItemStack {
        match self {
            Self::One if stack.count > 0 => ItemStack { count: 1, ..stack },
            _ => stack,
        }
    }
}
