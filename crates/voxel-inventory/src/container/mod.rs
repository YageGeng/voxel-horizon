mod pickup;
mod transfer;

use crate::Item;
use crate::stack::ItemStack;

pub use transfer::TransferAmount;

/// Inline storage with a capacity chosen by its owner. Slot order determines pickup priority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container<const N: usize> {
    /// Menus of this crate borrow the cells directly; every write keeps them valid.
    pub(crate) slots: [Option<ItemStack>; N],
}

impl<const N: usize> Default for Container<N> {
    /// Creates an empty container without a heap allocation.
    fn default() -> Self {
        Self { slots: [None; N] }
    }
}

impl<const N: usize> FromIterator<(usize, ItemStack)> for Container<N> {
    /// Puts each stack back into its slot, as when loading a saved container. Invalid
    /// stacks and slots past the capacity are skipped; a later stack replaces an earlier
    /// one in the same slot.
    fn from_iter<I: IntoIterator<Item = (usize, ItemStack)>>(
        stacks: I,
    ) -> Self {
        let mut container = Self::default();
        for (slot, stack) in stacks {
            if let Some(cell) = container.slots.get_mut(slot)
                && stack.is_valid()
            {
                *cell = Some(stack);
            }
        }
        container
    }
}

impl<const N: usize> AsRef<[Option<ItemStack>]> for Container<N> {
    /// Every cell in slot order, for reading a range such as a crafting grid.
    fn as_ref(&self) -> &[Option<ItemStack>] {
        &self.slots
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

    /// Wears the stack in `slot` by `amount` uses and clears the slot once it breaks;
    /// returns whether it broke. Items that do not wear out stay as they are.
    pub fn wear(&mut self, slot: usize, amount: u16) -> bool {
        let Some(cell) = self.slots.get_mut(slot) else {
            return false;
        };
        let Some(stack) = *cell else {
            return false;
        };
        *cell = stack.worn(amount);
        cell.is_none()
    }
}
