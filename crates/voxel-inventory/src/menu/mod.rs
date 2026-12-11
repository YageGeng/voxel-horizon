//! Vanilla-style container screens: every click, shift-click, double-click, drag and Mouse
//! Tweaks gesture of a menu over the containers it borrows. A menu is configured only by its
//! sections, so a new container block declares where its slots sit, what each takes and
//! where shift-clicks send them, and reuses all of this.

mod spread;

use std::ops::Range;

use crate::{Container, ItemStack, RecipeBook, TransferAmount};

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

impl Route {
    /// A route filling `section` from its first slot.
    #[must_use]
    pub const fn from_start(section: usize) -> Self {
        Self {
            section,
            reverse: false,
        }
    }

    /// A route filling `section` from its last slot.
    #[must_use]
    pub const fn from_end(section: usize) -> Self {
        Self {
            section,
            reverse: true,
        }
    }
}

/// A kind of stack, which a slot accepts or a shift-click rule moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemFilter {
    /// Every stack.
    Any,
    /// Stacks a smelting recipe cooks, like vanilla `canSmelt`.
    Smeltable,
    /// Stacks that burn in a furnace, like vanilla `isFuel`.
    Fuel,
    /// No stack, like the slot a furnace puts its result into.
    Nothing,
}

impl ItemFilter {
    /// Whether `stack` is of this kind; without recipes nothing smelts or burns.
    fn test(self, stack: ItemStack, recipes: Option<&RecipeBook>) -> bool {
        match self {
            Self::Any => true,
            Self::Smeltable => {
                recipes.is_some_and(|book| book.smelting(stack).is_some())
            },
            Self::Fuel => {
                recipes.is_some_and(|book| book.burn_time(stack.item).is_some())
            },
            Self::Nothing => false,
        }
    }
}

/// Where shift-clicks send a section's stacks of one kind, like a branch of vanilla
/// `quickMoveStack`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickMove {
    /// The stacks this rule moves.
    pub when: ItemFilter,
    /// Each entry is one `moveItemStackTo` over its sections taken together, tried only
    /// while the entries before it moved nothing.
    pub routes: &'static [&'static [Route]],
}

impl QuickMove {
    /// A rule moving every stack along `routes`.
    #[must_use]
    pub const fn any(routes: &'static [&'static [Route]]) -> Self {
        Self {
            when: ItemFilter::Any,
            routes,
        }
    }
}

/// What the slots of a section are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    /// One slot per container slot, taking the stacks the filter lets in, like vanilla
    /// `Slot.mayPlace`. Mouse Tweaks treats slots that take nothing as a crafting result:
    /// its wheel and drags move only the whole stack.
    Slots(ItemFilter),
    /// Vanilla crafting result: one slot showing what the section's cells, rows of `width`,
    /// craft. Nothing is put into it; each take uses one item from every occupied cell.
    Result { width: usize },
}

/// A run of one container's slots shown together, like a block of vanilla menu slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Index of the container among those the menu borrows, in the order they were added.
    /// Container 0 is the player's inventory, the side Mouse Tweaks' wheel trades with.
    pub container: usize,
    /// The container's slots in this section; a result section's crafting grid.
    pub cells: Range<usize>,
    /// Where shift-clicks send this section's stacks: the first rule whose kind matches,
    /// like vanilla `quickMoveStack`. A stack no rule matches stays.
    pub moves: &'static [QuickMove],
    pub kind: SectionKind,
}

impl Section {
    /// Number of menu slots: one per cell, or one for a result.
    fn slot_count(&self) -> usize {
        match self.kind {
            SectionKind::Slots(_) => self.cells.len(),
            SectionKind::Result { .. } => 1,
        }
    }

    /// What a result section's cells of `container` craft with `recipes`; `None` for other
    /// sections.
    #[must_use]
    pub fn crafted(
        &self,
        recipes: &RecipeBook,
        container: &[Option<ItemStack>],
    ) -> Option<ItemStack> {
        let SectionKind::Result { width } = self.kind else {
            return None;
        };
        recipes.craft(container.get(self.cells.clone())?, width)
    }

    /// The container slot behind this section's `index`th slot; `None` for a result.
    pub(crate) fn container_slot(&self, index: usize) -> Option<usize> {
        if let SectionKind::Result { .. } = self.kind {
            return None;
        }
        let slot = self.cells.start.checked_add(index)?;
        self.cells.contains(&slot).then_some(slot)
    }

    /// This section's slot indices from first to last, or from last to first.
    fn indices(
        &self,
        reverse: bool,
    ) -> impl DoubleEndedIterator<Item = usize> + Clone + use<> {
        let len = self.slot_count();
        (0..len).map(move |i| if reverse { len - 1 - i } else { i })
    }
}

/// One open screen: the containers it shows, cut into sections, and the stack the pointer
/// carries, like vanilla `AbstractContainerMenu`. Every action keeps each stack valid, and
/// apart from crafting it conserves items.
pub struct ContainerMenu<'a> {
    containers: Vec<&'a mut [Option<ItemStack>]>,
    sections: &'a [Section],
    carried: &'a mut Option<ItemStack>,
    /// What result sections craft with; without recipes they stay empty.
    recipes: Option<&'a RecipeBook>,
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
            recipes: None,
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

    /// Lets result sections craft, and slots tell fuels and smeltables, with `recipes`.
    #[must_use]
    pub fn recipes(mut self, recipes: &'a RecipeBook) -> Self {
        self.recipes = Some(recipes);
        self
    }

    /// The stack the pointer carries.
    #[must_use]
    pub fn carried(&self) -> Option<ItemStack> {
        *self.carried
    }

    /// The stack in `slot`, or what a result slot crafts; `None` for an empty slot and for a
    /// slot the menu lacks.
    #[must_use]
    pub fn stack(&self, slot: MenuSlot) -> Option<ItemStack> {
        self.cell(slot).flatten()
    }

    /// Contents of `slot`; `None` when the menu has no such slot.
    fn cell(&self, slot: MenuSlot) -> Option<Option<ItemStack>> {
        let section = self.sections.get(slot.section)?;
        let container = self.containers.get(section.container)?;
        if let SectionKind::Result { .. } = section.kind {
            return (slot.index == 0).then(|| {
                self.recipes
                    .and_then(|recipes| section.crafted(recipes, container))
            });
        }
        container.get(section.container_slot(slot.index)?).copied()
    }

    /// Replaces the contents of `slot`, if the menu has it; a result slot holds nothing.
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

    /// Whether `slot` is a crafting result, which is only taken from.
    #[must_use]
    pub fn is_result(&self, slot: MenuSlot) -> bool {
        self.sections.get(slot.section).is_some_and(|section| {
            matches!(section.kind, SectionKind::Result { .. })
        })
    }

    /// Whether `stack` may be put into `slot`, like vanilla `Slot.mayPlace`.
    #[must_use]
    pub fn accepts(&self, slot: MenuSlot, stack: ItemStack) -> bool {
        self.sections.get(slot.section).is_some_and(|section| {
            matches!(section.kind, SectionKind::Slots(filter)
                if filter.test(stack, self.recipes))
        })
    }

    /// Whether `slot` only gives, like a crafting or furnace result, which Mouse Tweaks
    /// moves only whole.
    fn is_output(&self, slot: MenuSlot) -> bool {
        self.sections.get(slot.section).is_some_and(|section| {
            matches!(
                section.kind,
                SectionKind::Result { .. }
                    | SectionKind::Slots(ItemFilter::Nothing)
            )
        })
    }

    /// Every slot of the menu in menu order.
    fn slots(
        &self,
    ) -> impl DoubleEndedIterator<Item = MenuSlot> + Clone + use<'a> {
        let sections: &'a [Section] = self.sections;
        sections.iter().enumerate().flat_map(|(section, s)| {
            s.indices(false)
                .map(move |index| MenuSlot { section, index })
        })
    }

    /// Slots of `routes` taken together, in delivery order.
    fn targets(
        &self,
        routes: &'a [Route],
    ) -> impl Iterator<Item = MenuSlot> + Clone + use<'a> {
        let sections: &'a [Section] = self.sections;
        routes.iter().flat_map(move |route| {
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

    /// Slots across from `section` in menu order, as Mouse Tweaks' wheel sees them: the
    /// other containers for the player's inventory, and the player's inventory for the rest.
    fn across(
        &self,
        section: usize,
    ) -> impl DoubleEndedIterator<Item = MenuSlot> + Clone + use<'a> {
        let sections: &'a [Section] = self.sections;
        let player = sections.get(section).map(|s| s.container == 0);
        self.slots().filter(move |slot| {
            sections.get(slot.section).map(|s| s.container != 0) == player
        })
    }

    /// How many of `stack` fit into `slots`: room on matching stacks plus a full stack per
    /// empty slot, counting only slots that accept it.
    fn room(
        &self,
        slots: impl Iterator<Item = MenuSlot>,
        stack: ItemStack,
    ) -> u32 {
        slots
            .filter(|&slot| self.accepts(slot, stack))
            .map(|slot| match self.cell(slot) {
                Some(None) => u32::from(stack.item.max_stack_size()),
                Some(Some(existing)) if existing.stacks_with(stack) => {
                    u32::from(existing.room())
                },
                _ => 0,
            })
            .sum()
    }

    /// Vanilla `moveItemStackTo` over `slots`: tops up matching stacks in order, then puts
    /// the rest into the first empty slot, using only slots that accept the stack.
    fn deliver_into(
        &mut self,
        slots: impl Iterator<Item = MenuSlot> + Clone,
        stack: &mut ItemStack,
    ) {
        for target in slots.clone() {
            if stack.count == 0 {
                return;
            }
            if self.accepts(target, *stack)
                && let Some(mut existing) = self.stack(target)
                && existing.stacks_with(*stack)
            {
                existing.merge(stack);
                self.set(target, Some(existing));
            }
        }
        if stack.count > 0
            && let Some(empty) = slots.into_iter().find(|&t| {
                self.accepts(t, *stack) && self.cell(t) == Some(None)
            })
        {
            self.set(empty, Some(*stack));
            stack.count = 0;
        }
    }

    /// The routes shift-clicks send `stack` along from `section`: its first rule matching
    /// the stack's kind.
    fn routes(
        &self,
        section: usize,
        stack: ItemStack,
    ) -> &'a [&'static [Route]] {
        let sections: &'a [Section] = self.sections;
        sections
            .get(section)
            .and_then(|section| {
                section
                    .moves
                    .iter()
                    .find(|rule| rule.when.test(stack, self.recipes))
            })
            .map_or(&[], |rule| rule.routes)
    }

    /// Moves what fits of `stack` along its routes from `section`, like vanilla
    /// `quickMoveStack`: each route in turn until one takes something.
    fn deliver(&mut self, section: usize, stack: &mut ItemStack) {
        for routes in self.routes(section, *stack) {
            let before = stack.count;
            self.deliver_into(self.targets(routes), stack);
            if stack.count < before {
                return;
            }
        }
    }

    /// Whether all of `stack` fits along its routes from `section`: into the first route
    /// that takes anything, as [`Self::deliver`] would use.
    fn fits(&self, section: usize, stack: ItemStack) -> bool {
        self.routes(section, stack)
            .iter()
            .map(|routes| self.room(self.targets(routes), stack))
            .find(|&room| room > 0)
            .is_some_and(|room| room >= u32::from(stack.count))
    }

    /// Takes the whole stack of `slot`. A result slot crafts its batch, using one item from
    /// every occupied cell of its grid, like vanilla `ResultSlot.onTake`.
    fn take_whole(&mut self, slot: MenuSlot) -> Option<ItemStack> {
        let batch = self.stack(slot)?;
        if !self.is_result(slot) {
            self.set(slot, None);
            return Some(batch);
        }
        let section = self.sections.get(slot.section)?;
        let cells = self.containers.get_mut(section.container)?;
        for cell in cells.get_mut(section.cells.clone())?.iter_mut() {
            *cell = cell.and_then(|stack| stack.with_count(stack.count - 1));
        }
        Some(batch)
    }

    /// Vanilla take from a slot that cannot take the carried stack back, like a result: the
    /// whole stack onto an empty pointer, or onto a carried stack of the same kind with room
    /// for all of it; otherwise nothing.
    fn pick_whole(&mut self, slot: MenuSlot) {
        let Some(batch) = self.stack(slot) else {
            return;
        };
        let carried = match *self.carried {
            None => batch,
            Some(held)
                if held.stacks_with(batch) && held.room() >= batch.count =>
            {
                ItemStack {
                    count: held.count + batch.count,
                    ..held
                }
            },
            Some(_) => return,
        };
        if self.take_whole(slot).is_some() {
            *self.carried = Some(carried);
        }
    }

    /// Vanilla left or right click on `slot`. With nothing carried it picks up the whole stack
    /// or the larger half. While carrying, it puts down all or one into an empty or matching
    /// slot, up to a full stack, and swaps with a different stack. A result slot is taken
    /// whole by either button; a slot that cannot take the carried stack gives its own
    /// stack only whole, onto a carried stack of the same kind.
    pub fn click(&mut self, slot: MenuSlot, button: Button) {
        if self.is_result(slot) {
            self.pick_whole(slot);
            return;
        }
        let Some(cell) = self.cell(slot) else {
            return;
        };
        let (cell, carried) = match (cell, *self.carried) {
            (None, None) => return,
            (cell, Some(held)) if !self.accepts(slot, held) => {
                if cell.is_some_and(|stack| stack.stacks_with(held)) {
                    self.pick_whole(slot);
                }
                return;
            },
            (Some(stack), None) => {
                let taken = match button {
                    Button::Left => stack.count,
                    Button::Right => stack.count.div_ceil(2),
                };
                (
                    stack.with_count(stack.count - taken),
                    stack.with_count(taken),
                )
            },
            (Some(stack), Some(held)) if !stack.stacks_with(held) => {
                (Some(held), Some(stack))
            },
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
            },
        };
        self.set(slot, cell);
        *self.carried = carried;
    }

    /// Vanilla shift-click: sends the stack in `slot` along its section's routes, topping up
    /// matching stacks before filling the first empty slot. What does not fit stays. A
    /// result slot crafts again and again while its whole batch fits and stays the same item.
    pub fn quick_move(&mut self, slot: MenuSlot) {
        let Some(mut stack) = self.stack(slot) else {
            return;
        };
        if !self.is_result(slot) {
            self.deliver(slot.section, &mut stack);
            self.set(slot, stack.with_count(stack.count));
            return;
        }
        // Vanilla drops what the last batch cannot fit; a batch here moves only whole, since a
        // throw from the menu can fail.
        let item = stack.item;
        while let Some(batch) =
            self.stack(slot).filter(|batch| batch.item == item)
            && self.fits(slot.section, batch)
            && let Some(mut batch) = self.take_whole(slot)
        {
            self.deliver(slot.section, &mut batch);
        }
    }

    /// Vanilla shift double-click: shift-clicks every stack in `section` that stacks with
    /// `kind`. Vanilla covers the whole container; one section keeps the player's main storage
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

    /// Exchanges the cursor with one slot, respecting filters and consuming virtual output once.
    pub fn swap_carried(&mut self, slot: MenuSlot) {
        if self.is_result(slot) {
            if self.carried.is_none() {
                self.pick_whole(slot);
            }
        } else if let Some(previous) = self.cell(slot)
            && self.carried.is_none_or(|stack| self.accepts(slot, stack))
        {
            self.set(slot, *self.carried);
            *self.carried = previous;
        }
    }

    /// Vanilla number-key swap: exchanges the stacks of two slots, only with nothing carried
    /// and only when each slot accepts the stack it would get. A result slot only moves its
    /// batch into the other slot, and only when that is empty.
    pub fn swap(&mut self, a: MenuSlot, b: MenuSlot) {
        if self.carried.is_some() {
            return;
        }
        let (Some(first), Some(second)) = (self.cell(a), self.cell(b)) else {
            return;
        };
        match (self.is_result(a), self.is_result(b)) {
            (false, false)
                if second.is_none_or(|stack| self.accepts(a, stack))
                    && first.is_none_or(|stack| self.accepts(b, stack)) =>
            {
                self.set(a, second);
                self.set(b, first);
            },
            (true, false) if second.is_none() => {
                let batch = self.take_whole(a);
                self.set(b, batch);
            },
            (false, true) if first.is_none() => {
                let batch = self.take_whole(b);
                self.set(a, batch);
            },
            _ => {},
        }
    }

    /// Vanilla double-click on the emptied `slot`: fills the carried stack from matching stacks
    /// in menu order, partial stacks before full ones, up to a full stack. Result slots are
    /// never collected from, and a slot that cannot take the stack back gives it only whole.
    pub fn collect(&mut self, slot: MenuSlot) {
        let Some(mut held) = *self.carried else {
            return;
        };
        if self.is_result(slot) || self.cell(slot) != Some(None) {
            return;
        }
        for take_full in [false, true] {
            for slot in self.slots() {
                if held.is_full() {
                    break;
                }
                if !self.is_result(slot)
                    && let Some(mut stack) = self.stack(slot)
                    && stack.stacks_with(held)
                    && (take_full || !stack.is_full())
                    && (self.accepts(slot, stack) || held.room() >= stack.count)
                {
                    held.merge(&mut stack);
                    self.set(slot, stack.with_count(stack.count));
                }
            }
        }
        *self.carried = Some(held);
    }

    /// Mouse Tweaks' left drag with an item: takes a matching stack in `slot` onto the
    /// carried one, only if all of it fits; over a result slot it crafts one batch the same
    /// way.
    pub fn gather(&mut self, slot: MenuSlot) {
        if self.carried.is_some() {
            self.pick_whole(slot);
        }
    }

    /// Mouse Tweaks' right drag: puts one carried item into `slot` if it accepts the item and
    /// is empty or holds the same kind with room. It never swaps.
    pub fn drip(&mut self, slot: MenuSlot) {
        let Some(held) = *self.carried else {
            return;
        };
        if self.accepts(slot, held)
            && self.cell(slot).is_some_and(|cell| {
                cell.is_none_or(|stack| stack.stacks_with(held))
            })
        {
            self.click(slot, Button::Right);
        }
    }

    /// Mouse Tweaks' wheel down over `slot`: sends one of its items across, onto matching
    /// stacks first and then into the first empty slot that accepts it, in menu order. Over
    /// a result slot it moves the whole stack across when all of it fits, or onto a carried
    /// stack of the same kind. A carried stack of the hovered kind blocks the wheel.
    pub fn push(&mut self, slot: MenuSlot) {
        let Some(stack) = self.stack(slot) else {
            return;
        };
        if self.is_output(slot) {
            match *self.carried {
                None if self.room(self.across(slot.section), stack)
                    >= u32::from(stack.count) =>
                {
                    if let Some(mut batch) = self.take_whole(slot) {
                        self.deliver_into(
                            self.across(slot.section),
                            &mut batch,
                        );
                    }
                },
                Some(held) if held.stacks_with(stack) => self.pick_whole(slot),
                _ => {},
            }
            return;
        }
        if self.carried.is_some_and(|held| held.stacks_with(stack)) {
            return;
        }
        let mut one = ItemStack { count: 1, ..stack };
        self.deliver_into(self.across(slot.section), &mut one);
        if one.count == 0 {
            self.set(slot, stack.with_count(stack.count - 1));
        }
    }

    /// Mouse Tweaks' wheel up over `slot`: brings one matching item from across, searching
    /// from the last slot in menu order; from a result slot it takes the whole stack, only
    /// when all of it fits. Over a result slot it only takes onto a carried stack of the
    /// same kind. A carried stack of the hovered kind blocks the wheel.
    pub fn pull(&mut self, slot: MenuSlot) {
        let Some(stack) = self.stack(slot) else {
            return;
        };
        if self.is_output(slot) {
            if self.carried.is_some_and(|held| held.stacks_with(stack)) {
                self.pick_whole(slot);
            }
            return;
        }
        if stack.is_full()
            || self.carried.is_some_and(|held| held.stacks_with(stack))
        {
            return;
        }
        let Some((from, given)) =
            self.across(slot.section).rev().find_map(|from| {
                self.stack(from)
                    .filter(|given| given.stacks_with(stack))
                    .map(|given| (from, given))
            })
        else {
            return;
        };
        if !self.is_output(from) {
            self.set(from, given.with_count(given.count - 1));
            self.set(slot, stack.with_count(stack.count + 1));
        } else if stack.room() >= given.count
            && let Some(batch) = self.take_whole(from)
        {
            self.set(slot, stack.with_count(stack.count + batch.count));
        }
    }

    /// What [`Self::take`] would take from `slot`: `amount` of its stack, or a result's
    /// whole batch.
    #[must_use]
    pub fn portion(
        &self,
        slot: MenuSlot,
        amount: TransferAmount,
    ) -> Option<ItemStack> {
        let stack = self.stack(slot)?;
        Some(if self.is_result(slot) {
            stack
        } else {
            amount.portion(stack)
        })
    }

    /// Takes [`Self::portion`] from `slot` to throw it, like vanilla drop key over a slot;
    /// only with nothing carried. A result slot crafts its batch.
    pub fn take(
        &mut self,
        slot: MenuSlot,
        amount: TransferAmount,
    ) -> Option<ItemStack> {
        if self.carried.is_some() {
            return None;
        }
        if self.is_result(slot) {
            return self.take_whole(slot);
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
