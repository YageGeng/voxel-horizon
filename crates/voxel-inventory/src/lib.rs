//! Fixed-capacity item containers, the menus that move items between their slots, the
//! crafting recipes their result slots make, and the furnace that smelts.

mod container;
mod furnace;
mod item;
mod knapping;
mod layout;
mod menu;
mod recipe;
mod stack;

/// Shared survival bag layout: nine hotbar slots, 27 storage slots and one offhand.
pub const PLAYER_INVENTORY_SLOTS: usize = 37;

pub use container::{Container, TransferAmount};
pub use furnace::{Furnace, FurnaceTimers};
pub use item::Item;
pub use knapping::{KnappingPattern, KnappingRecipe};
pub use layout::{
    CHEST_SLOTS, ContainerKind, ContainerOp, ContainerSlot, HOTBAR_SLOTS,
    MenuLayout, OFFHAND,
};
pub use menu::{
    Button, ContainerMenu, ItemFilter, MenuSlot, QuickMove, Route, Section,
    SectionKind, Spread, SpreadPlan,
};
pub use recipe::{Ingredient, Recipe, RecipeBook, RecipeError, Smelting};
pub use stack::{ItemComponents, ItemStack};
