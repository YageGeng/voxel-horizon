mod pickup;
mod transfer;

use crate::stack::ItemStack;

pub use pickup::Pickup;
pub use transfer::TransferAmount;

/// Inline storage with a capacity chosen by its owner. Slot order determines pickup priority.
#[derive(Debug)]
pub struct Container<const N: usize> {
    slots: [Option<ItemStack>; N],
}

impl<const N: usize> Default for Container<N> {
    /// Creates an empty container without a heap allocation.
    fn default() -> Self {
        Self { slots: [None; N] }
    }
}

impl<const N: usize> Container<N> {
    /// Reads a slot without exposing mutable access to its count.
    pub fn stack(&self, slot: usize) -> Option<ItemStack> {
        self.slots.get(slot).copied().flatten()
    }

    /// Removes one item and returns its kind, clearing the slot when the last item is taken.
    pub fn take_one(&mut self, slot: usize) -> Option<u16> {
        let cell = self.slots.get_mut(slot)?;
        let stack = cell.as_mut()?;
        let block = stack.block;
        stack.count -= 1;
        if stack.count == 0 {
            *cell = None;
        }
        Some(block)
    }
}
