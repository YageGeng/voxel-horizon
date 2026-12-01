use super::Container;
use crate::stack::ItemStack;

/// A compatible destination borrowed across a fallible operation.
#[must_use = "commit the reservation after the item is acquired"]
pub struct Pickup<'a> {
    slot: &'a mut Option<ItemStack>,
    block: u16,
}

impl Pickup<'_> {
    /// Fills this slot up to its limit and leaves any surplus in the source.
    fn fill(self, source: &mut ItemStack) {
        self.slot
            .get_or_insert(ItemStack {
                block: self.block,
                count: 0,
            })
            .merge(source);
    }

    /// Adds the reserved item. The exclusive slot borrow keeps its capacity valid.
    pub fn commit(self) {
        let mut one = ItemStack {
            block: self.block,
            count: 1,
        };
        self.fill(&mut one);
    }
}

impl<const N: usize> Container<N> {
    /// Yields compatible partial stacks in slot order, followed by the first empty cell.
    fn destinations(&mut self, block: u16) -> impl Iterator<Item = Pickup<'_>> {
        let mut slots = self.slots.iter_mut();
        let mut empty = None;
        std::iter::from_fn(move || {
            for slot in slots.by_ref() {
                match slot {
                    Some(stack)
                        if stack.block == block
                            && stack.count < ItemStack::LIMIT =>
                    {
                        return Some(Pickup { slot, block });
                    }
                    None if empty.is_none() => empty = Some(slot),
                    _ => {}
                }
            }
            empty.take().map(|slot| Pickup { slot, block })
        })
    }

    /// Reserves space for one non-air item without modifying the inventory.
    pub fn reserve_one(&mut self, block: u16) -> Option<Pickup<'_>> {
        if block == 0 {
            return None;
        }
        self.destinations(block).next()
    }

    /// Returns only the count that could not fit in the container.
    pub fn insert(&mut self, mut stack: ItemStack) -> u8 {
        if stack.is_valid() {
            for slot in self.destinations(stack.block) {
                slot.fill(&mut stack);
                if stack.count == 0 {
                    break;
                }
            }
        }
        stack.count
    }

    /// Collects an item immediately if a compatible slot has room.
    pub fn collect_one(&mut self, block: u16) -> bool {
        self.insert(ItemStack { block, count: 1 }) == 0
    }
}
