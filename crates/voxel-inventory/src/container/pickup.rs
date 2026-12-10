use std::ops::Range;

use super::Container;
use crate::Item;
use crate::stack::ItemStack;

impl<const N: usize> Container<N> {
    /// Returns only the count that could not fit in the container. Partial stacks of the same
    /// kind fill in slot order, then the first empty slot takes the rest, which always fits
    /// since a valid stack is within its slot limit. An empty slot keeps the arriving
    /// components, so worn items stay worn.
    pub fn insert(&mut self, stack: ItemStack) -> u8 {
        self.insert_within(0..N, stack)
    }

    /// [`Self::insert`] limited to `cells`, so an owner can keep some cells out of automatic
    /// filling; cells outside the range are never touched. Returns the count left over.
    pub fn insert_within(
        &mut self,
        cells: Range<usize>,
        mut stack: ItemStack,
    ) -> u8 {
        let Some(slots) = self.slots.get_mut(cells) else {
            return stack.count;
        };
        if !stack.is_valid() {
            return stack.count;
        }
        for slot in slots.iter_mut().flatten() {
            slot.merge(&mut stack);
            if stack.count == 0 {
                return 0;
            }
        }
        match slots.iter_mut().find(|slot| slot.is_none()) {
            Some(empty) => {
                *empty = Some(stack);
                0
            },
            None => stack.count,
        }
    }

    /// Collects an item immediately if a compatible slot has room.
    pub fn collect_one(&mut self, item: Item) -> bool {
        self.insert(ItemStack::new(item, 1)) == 0
    }
}
