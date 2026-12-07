use std::num::NonZeroU16;

/// An item kind as issued by the content pack's item registry. Like a reference to an MC
/// `Item`, it carries the default components that containers check, the slot limit and
/// the wear limit, so containers need no registry to stack it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Item {
    id: u16,
    max_stack_size: u8,
    /// `None` for items that do not wear out.
    max_damage: Option<NonZeroU16>,
}

impl Item {
    /// Creates a handle; only the item registry and tests should name raw ids.
    #[must_use]
    pub const fn new(id: u16, max_stack_size: u8) -> Self {
        Self {
            id,
            max_stack_size,
            max_damage: None,
        }
    }

    /// The same item wearing out after `max_damage` uses, like vanilla `minecraft:max_damage`;
    /// `None` keeps it from wearing out.
    #[must_use]
    pub const fn with_max_damage(self, max_damage: Option<NonZeroU16>) -> Self {
        Self { max_damage, ..self }
    }

    /// Registry number; zero is never a real item.
    #[must_use]
    pub const fn id(self) -> u16 {
        self.id
    }

    /// Most items of this kind one slot holds.
    #[must_use]
    pub const fn max_stack_size(self) -> u8 {
        self.max_stack_size
    }

    /// Uses before a stack of this item breaks; `None` for items that do not wear out.
    #[must_use]
    pub const fn max_damage(self) -> Option<u16> {
        match self.max_damage {
            Some(max) => Some(max.get()),
            None => None,
        }
    }
}
