use crate::Item;

/// What one stack carries beyond its item, like vanilla data component patch: the values in
/// which it differs from its item's defaults. Stacks merge only when these match.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ItemComponents {
    /// Wear, like vanilla `minecraft:damage`; the stack breaks when it reaches the item's
    /// `max_damage`.
    pub damage: u16,
}

/// A nonempty stack as stored in a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub item: Item,
    pub count: u8,
    /// This stack's own data, such as wear.
    pub components: ItemComponents,
}

impl ItemStack {
    /// `count` items of a kind, as new.
    #[must_use]
    pub const fn new(item: Item, count: u8) -> Self {
        Self {
            item,
            count,
            components: ItemComponents { damage: 0 },
        }
    }

    /// A world or container stack holds between one and its item's slot limit of a real item,
    /// worn less than its item allows.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        let wear = match self.item.max_damage() {
            Some(max) => self.components.damage < max,
            None => self.components.damage == 0,
        };
        self.item.id() != 0
            && self.count > 0
            && self.count <= self.item.max_stack_size()
            && wear
    }

    /// Whether `other` is the same item with the same components, so the two can merge, like
    /// Vanilla `isSameItemSameComponents`.
    #[must_use]
    pub fn stacks_with(self, other: Self) -> bool {
        self.item == other.item && self.components == other.components
    }

    /// This stack worn by `amount` uses, like vanilla `hurtAndBreak`; `None` once it breaks.
    /// Items that do not wear out come back unchanged.
    #[must_use]
    pub fn worn(mut self, amount: u16) -> Option<Self> {
        let Some(max) = self.item.max_damage() else {
            return Some(self);
        };
        self.components.damage = self.components.damage.saturating_add(amount);
        (self.components.damage < max).then_some(self)
    }

    /// The same kind holding `count` items; `None` for zero, which is an empty slot.
    #[must_use]
    pub const fn with_count(self, count: u8) -> Option<Self> {
        if count == 0 {
            None
        } else {
            Some(Self { count, ..self })
        }
    }

    /// Whether no further item of this kind fits on this stack.
    #[must_use]
    pub const fn is_full(self) -> bool {
        self.count >= self.item.max_stack_size()
    }

    /// Items that still fit on this stack.
    #[must_use]
    pub const fn room(self) -> u8 {
        self.item.max_stack_size().saturating_sub(self.count)
    }

    /// Fills this compatible stack and leaves any surplus in the source.
    pub fn merge(&mut self, source: &mut Self) {
        if self.stacks_with(*source) {
            let moved = source.count.min(self.room());
            self.count += moved;
            source.count -= moved;
        }
    }
}
