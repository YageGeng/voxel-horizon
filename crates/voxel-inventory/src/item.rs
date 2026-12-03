/// An item kind as issued by the content pack's item registry. Like a reference to an MC
/// `Item`, it carries the slot limit, so containers need no registry to stack it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Item {
    id: u16,
    max_stack_size: u8,
}

impl Item {
    /// Creates a handle; only the item registry and tests should name raw ids.
    #[must_use]
    pub const fn new(id: u16, max_stack_size: u8) -> Self {
        Self { id, max_stack_size }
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
}
