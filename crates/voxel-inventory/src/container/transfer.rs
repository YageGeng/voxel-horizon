use super::Container;
use crate::stack::ItemStack;

/// Quantity requested by a slot transfer.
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

    /// Applies one transfer after both distinct slots have been resolved.
    fn apply(
        self,
        source: &mut Option<ItemStack>,
        target: &mut Option<ItemStack>,
    ) -> bool {
        let Some(mut stack) = *source else {
            return false;
        };
        if target.is_some_and(|other| !other.stacks_with(stack)) {
            if self == Self::One {
                return false;
            }
            std::mem::swap(source, target);
            return true;
        }

        let used = target.map_or(0, |other| other.count);
        let requested = self.portion(stack).count;
        let moved =
            requested.min(stack.item.max_stack_size().saturating_sub(used));
        if moved == 0 {
            return false;
        }
        *target = Some(ItemStack {
            count: used + moved,
            ..stack
        });
        stack.count -= moved;
        *source = (stack.count != 0).then_some(stack);
        true
    }
}

impl<const N: usize> Container<N> {
    /// Moves items between two slots of this container. Returns whether their contents changed.
    pub fn transfer_within(
        &mut self,
        from: usize,
        to: usize,
        amount: TransferAmount,
    ) -> bool {
        let Ok([source, target]) = self.slots.get_disjoint_mut([from, to])
        else {
            return false;
        };
        amount.apply(source, target)
    }

    /// Moves items into another container. Both endpoints must exist before either is modified.
    /// Equal slot numbers in different containers are valid. Returns whether the contents changed.
    pub fn transfer_to<const M: usize>(
        &mut self,
        from: usize,
        destination: &mut Container<M>,
        to: usize,
        amount: TransferAmount,
    ) -> bool {
        let (Some(source), Some(target)) =
            (self.slots.get_mut(from), destination.slots.get_mut(to))
        else {
            return false;
        };
        amount.apply(source, target)
    }
}
