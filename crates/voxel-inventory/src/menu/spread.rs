//! Vanilla quick craft: a held left button paints slots while carrying a stack, and its
//! release splits the stack evenly over them.

use super::{ContainerMenu, MenuSlot};
use crate::ItemStack;

/// Slots that a held left button has painted while carrying a stack, in painting order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spread(Vec<MenuSlot>);

/// What an even split over painted slots leaves: each painted slot's new stack and what is
/// still carried.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpreadPlan {
    pub slots: Vec<(MenuSlot, ItemStack)>,
    pub carried: Option<ItemStack>,
}

impl Spread {
    /// Paints `slot` if the carried stack can still share into it, like vanilla drag rules:
    /// an empty or matching slot that accepts the stack, not painted yet, while fewer slots
    /// than carried items are painted. Returns whether it was painted.
    pub fn paint(&mut self, menu: &ContainerMenu<'_>, slot: MenuSlot) -> bool {
        let Some(held) = menu.carried() else {
            return false;
        };
        let fits = menu.accepts(slot, held)
            && menu.cell(slot).is_some_and(|cell| {
                cell.is_none_or(|stack| stack.stacks_with(held))
            });
        if !fits
            || self.0.contains(&slot)
            || self.0.len() >= usize::from(held.count)
        {
            return false;
        }
        self.0.push(slot);
        true
    }

    /// The painted slots, in painting order.
    #[must_use]
    pub fn slots(&self) -> &[MenuSlot] {
        &self.0
    }
}

impl ContainerMenu<'_> {
    /// The even split of the carried stack over `spread`, like vanilla quick craft: each
    /// painted slot gets `carried ÷ slots` more, rounded down, up to a full stack. A slot that
    /// took a different item since it was painted gets nothing.
    #[must_use]
    pub fn plan(&self, spread: &Spread) -> SpreadPlan {
        let Some(held) = self.carried() else {
            return SpreadPlan::default();
        };
        // Painting stops at one slot per carried item, so the count fits in a u8.
        let painted = u8::try_from(spread.0.len().max(1)).unwrap_or(u8::MAX);
        let share = held.count / painted;
        let mut left = held.count;
        let slots = spread
            .0
            .iter()
            .filter_map(|&slot| {
                let base = match self.cell(slot)? {
                    None => 0,
                    Some(stack) if stack.stacks_with(held) => stack.count,
                    Some(_) => return None,
                };
                let count = (base + share).min(held.item.max_stack_size());
                left -= count - base;
                Some((slot, ItemStack { count, ..held }))
            })
            .collect();
        SpreadPlan {
            slots,
            carried: held.with_count(left),
        }
    }

    /// Applies the even split of [`Self::plan`].
    pub fn spread(&mut self, spread: &Spread) {
        let plan = self.plan(spread);
        for (slot, stack) in plan.slots {
            self.set(slot, Some(stack));
        }
        *self.carried = plan.carried;
    }
}
