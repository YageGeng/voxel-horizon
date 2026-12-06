//! Java-style container screens: every click, shift-click, double-click, drag and Mouse
//! Tweaks gesture of a menu over the containers it borrows. A menu is configured only by its
//! sections, so a new container block declares where its slots sit and where shift-clicks
//! send them, and reuses all of this.

mod spread;

use std::ops::Range;

use crate::{Container, ItemStack, TransferAmount};

pub use spread::{Spread, SpreadPlan};

/// Mouse button of a menu click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// A slot of a menu, by section and index within the section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MenuSlot {
    pub section: usize,
    pub index: usize,
}

/// A section that receives another's quick moves, filled from its first slot or, when
/// `reverse`, from its last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub section: usize,
    pub reverse: bool,
}

/// A run of one container's slots shown together, like a block of Java's menu slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Index of the container among those the menu borrows, in the order they were added.
    pub container: usize,
    /// The container's slots in this section.
    pub cells: Range<usize>,
    /// Sections that receive this one's quick moves, in priority order.
    pub routes: &'static [Route],
}

impl Section {
    /// The container slot behind this section's `index`th slot.
    fn container_slot(&self, index: usize) -> Option<usize> {
        let slot = self.cells.start.checked_add(index)?;
        self.cells.contains(&slot).then_some(slot)
    }

    /// This section's slot indices from first to last, or from last to first.
    fn indices(
        &self,
        reverse: bool,
    ) -> impl DoubleEndedIterator<Item = usize> + use<> {
        let len = self.cells.len();
        (0..len).map(move |i| if reverse { len - 1 - i } else { i })
    }
}

/// One open screen: the containers it shows, cut into sections, and the stack the pointer
/// carries, like Java's `AbstractContainerMenu`. Every action keeps each stack valid and
/// conserves items.
pub struct ContainerMenu<'a> {
    containers: Vec<&'a mut [Option<ItemStack>]>,
    sections: &'a [Section],
    carried: &'a mut Option<ItemStack>,
}

impl<'a> ContainerMenu<'a> {
    /// A menu of `sections` whose pointer carries `carried`; add its containers in order with
    /// [`Self::with`].
    #[must_use]
    pub fn new(
        sections: &'a [Section],
        carried: &'a mut Option<ItemStack>,
    ) -> Self {
        Self {
            containers: Vec::new(),
            sections,
            carried,
        }
    }

    /// Adds the next container, which sections name by its position.
    #[must_use]
    pub fn with<const N: usize>(
        mut self,
        container: &'a mut Container<N>,
    ) -> Self {
        self.containers.push(&mut container.slots);
        self
    }

    /// The stack the pointer carries.
    #[must_use]
    pub fn carried(&self) -> Option<ItemStack> {
        *self.carried
    }

    /// The stack in `slot`; `None` for an empty slot and for a slot the menu lacks.
    #[must_use]
    pub fn stack(&self, slot: MenuSlot) -> Option<ItemStack> {
        self.cell(slot).flatten()
    }

    /// Contents of `slot`; `None` when the menu has no such slot.
    fn cell(&self, slot: MenuSlot) -> Option<Option<ItemStack>> {
        let section = self.sections.get(slot.section)?;
        let index = section.container_slot(slot.index)?;
        self.containers.get(section.container)?.get(index).copied()
    }

    /// Replaces the contents of `slot`, if the menu has it.
    fn set(&mut self, slot: MenuSlot, stack: Option<ItemStack>) {
        let Some(section) = self.sections.get(slot.section) else {
            return;
        };
        if let Some(index) = section.container_slot(slot.index)
            && let Some(cell) = self
                .containers
                .get_mut(section.container)
                .and_then(|cells| cells.get_mut(index))
        {
            *cell = stack;
        }
    }

    /// Every slot of the menu in menu order.
    fn slots(&self) -> impl Iterator<Item = MenuSlot> + use<'a> {
        let sections: &'a [Section] = self.sections;
        sections.iter().enumerate().flat_map(|(section, s)| {
            s.indices(false)
                .map(move |index| MenuSlot { section, index })
        })
    }

    /// Slots of the sections that `section` sends quick moves to, in delivery order.
    fn targets(
        &self,
        section: usize,
    ) -> impl DoubleEndedIterator<Item = MenuSlot> + use<'a> {
        let sections: &'a [Section] = self.sections;
        sections
            .get(section)
            .into_iter()
            .flat_map(|s| s.routes)
            .flat_map(move |route| {
                sections
                    .get(route.section)
                    .into_iter()
                    .flat_map(|target| target.indices(route.reverse))
                    .map(|index| MenuSlot {
                        section: route.section,
                        index,
                    })
            })
    }

    /// Java's left or right click on `slot`. With nothing carried it picks up the whole stack
    /// or the larger half. While carrying, it puts down all or one into an empty or matching
    /// slot, up to a full stack, and swaps with a different stack.
    pub fn click(&mut self, slot: MenuSlot, button: Button) {
        let Some(cell) = self.cell(slot) else {
            return;
        };
        let (cell, carried) = match (cell, *self.carried) {
            (None, None) => return,
            (Some(stack), None) => {
                let taken = match button {
                    Button::Left => stack.count,
                    Button::Right => stack.count.div_ceil(2),
                };
                (
                    stack.with_count(stack.count - taken),
                    stack.with_count(taken),
                )
            }
            (Some(stack), Some(held)) if !stack.stacks_with(held) => {
                (Some(held), Some(stack))
            }
            (stack, Some(held)) => {
                let base = stack.unwrap_or(ItemStack { count: 0, ..held });
                let wanted = match button {
                    Button::Left => held.count,
                    Button::Right => 1,
                };
                let moved = wanted.min(base.room());
                (
                    base.with_count(base.count + moved),
                    held.with_count(held.count - moved),
                )
            }
        };
        self.set(slot, cell);
        *self.carried = carried;
    }

    /// Java's shift-click: sends the stack in `slot` along its section's routes, topping up
    /// matching stacks before filling the first empty slot. What does not fit stays.
    pub fn quick_move(&mut self, slot: MenuSlot) {
        let Some(mut stack) = self.stack(slot) else {
            return;
        };
        self.deliver(slot.section, &mut stack);
        self.set(slot, stack.with_count(stack.count));
    }

    /// Moves what fits of `stack` to the targets of `section`, like Java's
    /// `moveItemStackTo`: matching stacks in delivery order, then the first empty slot.
    fn deliver(&mut self, section: usize, stack: &mut ItemStack) {
        for target in self.targets(section) {
            if stack.count == 0 {
                return;
            }
            if let Some(mut existing) = self.stack(target)
                && existing.stacks_with(*stack)
            {
                existing.merge(stack);
                self.set(target, Some(existing));
            }
        }
        if stack.count > 0
            && let Some(empty) =
                self.targets(section).find(|&t| self.cell(t) == Some(None))
        {
            self.set(empty, Some(*stack));
            stack.count = 0;
        }
    }

    /// Java's shift double-click: shift-clicks every stack in `section` that stacks with
    /// `kind`. Java covers the whole container; one section keeps the player's main storage
    /// and hotbar from trading the same items back and forth.
    pub fn quick_move_all(&mut self, section: usize, kind: ItemStack) {
        let Some(indices) =
            self.sections.get(section).map(|s| s.indices(false))
        else {
            return;
        };
        for index in indices {
            let slot = MenuSlot { section, index };
            if self
                .stack(slot)
                .is_some_and(|stack| stack.stacks_with(kind))
            {
                self.quick_move(slot);
            }
        }
    }

    /// Java's number-key swap: exchanges the stacks of two slots, only with nothing carried.
    pub fn swap(&mut self, a: MenuSlot, b: MenuSlot) {
        if self.carried.is_some() {
            return;
        }
        let (Some(first), Some(second)) = (self.cell(a), self.cell(b)) else {
            return;
        };
        self.set(a, second);
        self.set(b, first);
    }

    /// Java's double-click on the emptied `slot`: fills the carried stack from matching stacks
    /// in menu order, partial stacks before full ones, up to a full stack.
    pub fn collect(&mut self, slot: MenuSlot) {
        let Some(mut held) = *self.carried else {
            return;
        };
        if self.cell(slot) != Some(None) {
            return;
        }
        for take_full in [false, true] {
            for slot in self.slots() {
                if held.is_full() {
                    break;
                }
                if let Some(mut stack) = self.stack(slot)
                    && stack.stacks_with(held)
                    && (take_full || !stack.is_full())
                {
                    held.merge(&mut stack);
                    self.set(slot, stack.with_count(stack.count));
                }
            }
        }
        *self.carried = Some(held);
    }

    /// Mouse Tweaks' left drag with an item: pulls a matching stack in `slot` onto the
    /// carried one, up to a full stack.
    pub fn gather(&mut self, slot: MenuSlot) {
        let (Some(mut held), Some(mut stack)) =
            (*self.carried, self.stack(slot))
        else {
            return;
        };
        if held.stacks_with(stack) {
            held.merge(&mut stack);
            self.set(slot, stack.with_count(stack.count));
            *self.carried = Some(held);
        }
    }

    /// Mouse Tweaks' wheel down: sends one item of `slot` where a shift-click would, only
    /// with nothing carried.
    pub fn push_one(&mut self, slot: MenuSlot) {
        if self.carried.is_some() {
            return;
        }
        let Some(stack) = self.stack(slot) else {
            return;
        };
        let mut one = ItemStack { count: 1, ..stack };
        self.deliver(slot.section, &mut one);
        if one.count == 0 {
            self.set(slot, stack.with_count(stack.count - 1));
        }
    }

    /// Mouse Tweaks' wheel up: brings one matching item into `slot` from the sections a
    /// shift-click would send it to, searching from the last of them, only with nothing
    /// carried.
    pub fn pull_one(&mut self, slot: MenuSlot) {
        if self.carried.is_some() {
            return;
        }
        let Some(stack) = self.stack(slot).filter(|stack| !stack.is_full())
        else {
            return;
        };
        let source = self.targets(slot.section).rev().find_map(|from| {
            self.stack(from)
                .filter(|given| given.stacks_with(stack))
                .map(|given| (from, given))
        });
        if let Some((from, given)) = source {
            self.set(from, given.with_count(given.count - 1));
            self.set(slot, stack.with_count(stack.count + 1));
        }
    }

    /// Takes `amount` from `slot` to throw it, like Java's drop key over a slot; only with
    /// nothing carried.
    pub fn take(
        &mut self,
        slot: MenuSlot,
        amount: TransferAmount,
    ) -> Option<ItemStack> {
        if self.carried.is_some() {
            return None;
        }
        let stack = self.stack(slot)?;
        let taken = amount.portion(stack);
        self.set(slot, stack.with_count(stack.count - taken.count));
        Some(taken)
    }

    /// Takes `amount` from the carried stack, as when it is thrown out of the menu.
    pub fn take_carried(
        &mut self,
        amount: TransferAmount,
    ) -> Option<ItemStack> {
        let held = (*self.carried)?;
        let taken = amount.portion(held);
        *self.carried = held.with_count(held.count - taken.count);
        Some(taken)
    }
}
