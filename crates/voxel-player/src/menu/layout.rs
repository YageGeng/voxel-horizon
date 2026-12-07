//! The menus the player opens: which slots each shows, cut into sections, what each takes,
//! and where a shift-click sends them. A new container block declares its layout here and reuses every
//! click, drag and shortcut of the menu.
use voxel_inventory::{
    ItemFilter, MenuSlot, QuickMove, Route, Section, SectionKind,
};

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
    /// Whether the first three sections are a furnace's ingredient, fuel and result, which
    /// the panel draws in one row with the flame and the progress arrow, like vanilla
    /// furnace screen.
    pub(crate) furnace: bool,
}

impl MenuLayout {
    /// Every menu borrows the player's inventory first.
    pub(crate) const PLAYER: usize = 0;
    /// Every menu borrows the player's crafting grid second.
    pub(crate) const GRID: usize = 1;
    /// A block's menu borrows the block's container third.
    pub(crate) const BLOCK: usize = 2;

    /// The inventory screen, like vanilla `InventoryMenu`: the 2×2 crafting result and grid,
    /// main storage and the hotbar. The result fills the hotbar from its right end and then
    /// main storage from its last slot; the grid empties into main storage and then the
    /// hotbar; main storage and the hotbar shift-click into each other.
    pub(crate) const INVENTORY: Self = Self {
        title: "menu.inventory",
        sections: &[
            Section {
                container: Self::GRID,
                cells: 0..4,
                moves: &[QuickMove::any(&[&[
                    Route::from_end(3),
                    Route::from_end(2),
                ]])],
                kind: SectionKind::Result { width: 2 },
            },
            Section {
                container: Self::GRID,
                cells: 0..4,
                moves: &[QuickMove::any(&[&[
                    Route::from_start(2),
                    Route::from_start(3),
                ]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                moves: &[QuickMove::any(&[&[Route::from_start(3)]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                moves: &[QuickMove::any(&[&[Route::from_start(2)]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
        ],
        headings: &[Some("menu.crafting"), None, None, Some("menu.hotbar")],
        furnace: false,
    };

    /// A crafting table's screen, like vanilla `CraftingMenu`: the inventory screen with a 3×3
    /// grid, where main storage and the hotbar shift-click into the grid first and into each
    /// other only when the grid takes nothing.
    pub(crate) const CRAFTING: Self = Self {
        title: "menu.crafting",
        sections: &[
            Section {
                container: Self::GRID,
                cells: 0..Inventory::CRAFTING,
                moves: &[QuickMove::any(&[&[
                    Route::from_end(3),
                    Route::from_end(2),
                ]])],
                kind: SectionKind::Result { width: 3 },
            },
            Section {
                container: Self::GRID,
                cells: 0..Inventory::CRAFTING,
                moves: &[QuickMove::any(&[&[
                    Route::from_start(2),
                    Route::from_start(3),
                ]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                moves: &[QuickMove::any(&[
                    &[Route::from_start(1)],
                    &[Route::from_start(3)],
                ])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                moves: &[QuickMove::any(&[
                    &[Route::from_start(1)],
                    &[Route::from_start(2)],
                ])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
        ],
        headings: &[None, None, Some("menu.inventory"), Some("menu.hotbar")],
        furnace: false,
    };

    /// A chest's screen, like vanilla `ChestMenu`: the chest shift-clicks into the hotbar from
    /// its right end and then main storage from its last slot, and both fill the chest from
    /// its first slot.
    pub(crate) const CHEST: Self = Self {
        title: "menu.chest",
        sections: &[
            Section {
                container: Self::BLOCK,
                cells: 0..voxel_world::CHEST_SLOTS,
                moves: &[QuickMove::any(&[&[
                    Route::from_end(2),
                    Route::from_end(1),
                ]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                moves: &[QuickMove::any(&[&[Route::from_start(0)]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                moves: &[QuickMove::any(&[&[Route::from_start(0)]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
        ],
        headings: &[None, Some("menu.inventory"), Some("menu.hotbar")],
        furnace: false,
    };

    /// A furnace's screen, like vanilla `FurnaceMenu`: the ingredient, the fuel slot that
    /// takes only fuel and the result that only gives, then main storage and the hotbar. The
    /// furnace's slots shift-click into main storage and then the hotbar, the result into the
    /// hotbar from its right end first. The player's stacks go by kind: what smelts only to
    /// the ingredient, other fuel only to the fuel slot, anything else between main storage
    /// and the hotbar.
    pub(crate) const FURNACE: Self = Self {
        title: "menu.furnace",
        sections: &[
            Section {
                container: Self::BLOCK,
                cells: 0..1,
                moves: &[QuickMove::any(&[&[
                    Route::from_start(3),
                    Route::from_start(4),
                ]])],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::BLOCK,
                cells: 1..2,
                moves: &[QuickMove::any(&[&[
                    Route::from_start(3),
                    Route::from_start(4),
                ]])],
                kind: SectionKind::Slots(ItemFilter::Fuel),
            },
            Section {
                container: Self::BLOCK,
                cells: 2..3,
                moves: &[QuickMove::any(&[&[
                    Route::from_end(4),
                    Route::from_end(3),
                ]])],
                kind: SectionKind::Slots(ItemFilter::Nothing),
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                moves: &[
                    QuickMove {
                        when: ItemFilter::Smeltable,
                        routes: &[&[Route::from_start(0)]],
                    },
                    QuickMove {
                        when: ItemFilter::Fuel,
                        routes: &[&[Route::from_start(1)]],
                    },
                    QuickMove::any(&[&[Route::from_start(4)]]),
                ],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                moves: &[
                    QuickMove {
                        when: ItemFilter::Smeltable,
                        routes: &[&[Route::from_start(0)]],
                    },
                    QuickMove {
                        when: ItemFilter::Fuel,
                        routes: &[&[Route::from_start(1)]],
                    },
                    QuickMove::any(&[&[Route::from_start(3)]]),
                ],
                kind: SectionKind::Slots(ItemFilter::Any),
            },
        ],
        headings: &[
            None,
            None,
            None,
            Some("menu.inventory"),
            Some("menu.hotbar"),
        ],
        furnace: true,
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
