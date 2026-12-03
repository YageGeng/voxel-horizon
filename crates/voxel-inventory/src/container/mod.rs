mod pickup;
mod transfer;

use crate::Item;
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

    /// Removes the requested portion and frees the cell when its last item leaves.
    pub fn take(
        &mut self,
        slot: usize,
        amount: TransferAmount,
    ) -> Option<ItemStack> {
        let cell = self.slots.get_mut(slot)?;
        let stack = (*cell)?;
        let removed = amount.portion(stack);
        let remaining = stack.count - removed.count;
        *cell = (remaining > 0).then_some(ItemStack {
            count: remaining,
            ..stack
        });
        Some(removed)
    }

    /// Removes one item and returns its kind, clearing the slot when the last item is taken.
    pub fn take_one(&mut self, slot: usize) -> Option<Item> {
        self.take(slot, TransferAmount::One).map(|stack| stack.item)
    }
}
