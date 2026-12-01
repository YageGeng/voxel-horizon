use super::Container;
use crate::stack::ItemStack;

/// An insertion held across a fallible operation, such as mining a block.
/// Dropping the reservation without committing leaves the container unchanged.
#[must_use = "commit the reservation after the item is acquired"]
pub struct Pickup<'a> {
    slot: &'a mut Option<ItemStack>,
    block: u16,
}

impl Pickup<'_> {
    /// Adds the reserved item. The exclusive slot borrow keeps its capacity valid.
    pub fn commit(self) {
        let stack = self.slot.get_or_insert(ItemStack {
            block: self.block,
            count: 0,
        });
        stack.count += 1;
    }
}

impl<const N: usize> Container<N> {
    /// Reserves space for one item. An existing stack takes precedence over the first empty slot.
    pub fn reserve_one(&mut self, block: u16) -> Option<Pickup<'_>> {
        // The block registry reserves kind zero for air.
        if block == 0 {
            return None;
        }
        let mut first_empty = None;
        for slot in &mut self.slots {
            match slot {
                Some(stack)
                    if stack.block == block
                        && stack.count < ItemStack::LIMIT =>
                {
                    return Some(Pickup { slot, block });
                }
                None if first_empty.is_none() => first_empty = Some(slot),
                _ => {}
            }
        }
        first_empty.map(|slot| Pickup { slot, block })
    }

    /// Collects an item immediately if a compatible slot has room.
    pub fn collect_one(&mut self, block: u16) -> bool {
        let Some(pickup) = self.reserve_one(block) else {
            return false;
        };
        pickup.commit();
        true
    }
}
