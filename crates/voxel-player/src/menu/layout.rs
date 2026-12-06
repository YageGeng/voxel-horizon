//! The menus the player opens: which slots each shows, cut into sections, and where a
//! shift-click sends them. A new container block declares its layout here and reuses every
//! click, drag and shortcut of the menu.
use voxel_inventory::{MenuSlot, Route, Section, SectionKind};

use crate::Inventory;

/// One screen: its title, its sections in display order and the heading above each.
pub(crate) struct MenuLayout {
    /// Translation key of the screen title, also naming the screen's entity.
    pub(crate) title: &'static str,
    /// Sections over the player's inventory, container [`Self::PLAYER`], the player's
    /// crafting grid, container [`Self::GRID`], and the opened block's, container
    /// [`Self::BLOCK`]. A result section is followed by its grid's section, and the panel
    /// draws the two in one row.
    pub(crate) sections: &'static [Section],
    /// Translation key of the heading above each section, if it has one.
    pub(crate) headings: &'static [Option<&'static str>],
}

impl MenuLayout {
    /// Every menu borrows the player's inventory first.
    pub(crate) const PLAYER: usize = 0;
    /// Every menu borrows the player's crafting grid second.
    pub(crate) const GRID: usize = 1;
    /// A block's menu borrows the block's container third.
    pub(crate) const BLOCK: usize = 2;

    /// The inventory screen, like Java's `InventoryMenu`: the 2×2 crafting result and grid,
    /// main storage and the hotbar. The result fills the hotbar from its right end and then
    /// main storage from its last slot; the grid empties into main storage and then the
    /// hotbar; main storage and the hotbar shift-click into each other.
    pub(crate) const INVENTORY: Self = Self {
        title: "menu.inventory",
        sections: &[
            Section {
                container: Self::GRID,
                cells: 0..4,
                routes: &[&[Route::from_end(3), Route::from_end(2)]],
                kind: SectionKind::Result { width: 2 },
            },
            Section {
                container: Self::GRID,
                cells: 0..4,
                routes: &[&[Route::from_start(2), Route::from_start(3)]],
                kind: SectionKind::Slots,
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                routes: &[&[Route::from_start(3)]],
                kind: SectionKind::Slots,
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                routes: &[&[Route::from_start(2)]],
                kind: SectionKind::Slots,
            },
        ],
        headings: &[Some("menu.crafting"), None, None, Some("menu.hotbar")],
    };

    /// A crafting table's screen, like Java's `CraftingMenu`: the inventory screen with a 3×3
    /// grid, where main storage and the hotbar shift-click into the grid first and into each
    /// other only when the grid takes nothing.
    pub(crate) const CRAFTING: Self = Self {
        title: "menu.crafting",
        sections: &[
            Section {
                container: Self::GRID,
                cells: 0..Inventory::CRAFTING,
                routes: &[&[Route::from_end(3), Route::from_end(2)]],
                kind: SectionKind::Result { width: 3 },
            },
            Section {
                container: Self::GRID,
                cells: 0..Inventory::CRAFTING,
                routes: &[&[Route::from_start(2), Route::from_start(3)]],
                kind: SectionKind::Slots,
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                routes: &[&[Route::from_start(1)], &[Route::from_start(3)]],
                kind: SectionKind::Slots,
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                routes: &[&[Route::from_start(1)], &[Route::from_start(2)]],
                kind: SectionKind::Slots,
            },
        ],
        headings: &[None, None, Some("menu.inventory"), Some("menu.hotbar")],
    };

    /// A chest's screen, like Java's `ChestMenu`: the chest shift-clicks into the hotbar from
    /// its right end and then main storage from its last slot, and both fill the chest from
    /// its first slot.
    pub(crate) const CHEST: Self = Self {
        title: "menu.chest",
        sections: &[
            Section {
                container: Self::BLOCK,
                cells: 0..voxel_world::CHEST_SLOTS,
                routes: &[&[Route::from_end(2), Route::from_end(1)]],
                kind: SectionKind::Slots,
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                routes: &[&[Route::from_start(0)]],
                kind: SectionKind::Slots,
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                routes: &[&[Route::from_start(0)]],
                kind: SectionKind::Slots,
            },
        ],
        headings: &[None, Some("menu.inventory"), Some("menu.hotbar")],
    };

    /// The menu slot of the player's `index`th hotbar slot, which number keys swap with.
    pub(crate) fn hotbar(&self, index: usize) -> Option<MenuSlot> {
        let section = self.sections.iter().position(|section| {
            section.container == Self::PLAYER
                && section.cells == (0..Inventory::HOTBAR)
        })?;
        (index < Inventory::HOTBAR).then_some(MenuSlot { section, index })
    }
}
