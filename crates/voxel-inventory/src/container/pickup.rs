use super::Container;
use crate::Item;
use crate::stack::ItemStack;

impl<const N: usize> Container<N> {
    /// Returns only the count that could not fit in the container. Partial stacks of the same
    /// kind fill in slot order, then the first empty slot takes the rest, which always fits
    /// since a valid stack is within its slot limit. An empty slot keeps the arriving
    /// components, so worn items stay worn.
    pub fn insert(&mut self, mut stack: ItemStack) -> u8 {
        if !stack.is_valid() {
            return stack.count;
        }
        for slot in self.slots.iter_mut().flatten() {
            slot.merge(&mut stack);
            if stack.count == 0 {
                return 0;
            }
        }
        match self.slots.iter_mut().find(|slot| slot.is_none()) {
            Some(empty) => {
                *empty = Some(stack);
                0
            }
            None => stack.count,
        }
    }

    /// Collects an item immediately if a compatible slot has room.
    pub fn collect_one(&mut self, item: Item) -> bool {
        self.insert(ItemStack::new(item, 1)) == 0
    }
}
