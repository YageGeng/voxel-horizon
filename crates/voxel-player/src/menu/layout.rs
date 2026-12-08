//! The menus the player opens: which slots each shows, cut into sections, what each takes,
//! and where a shift-click sends them. A new container block declares its layout here and reuses every
//! click, drag and shortcut of the menu. Each screen names its sections with an enum in
//! display order, so routes and headings refer to sections by name, not by position.
use voxel_inventory::{
    ItemFilter, MenuSlot, QuickMove, Route, Section, SectionKind,
};

use crate::Inventory;

/// One screen: its title, its sections in display order and the text naming them.
pub(crate) struct MenuLayout {
    /// Translation key of the screen title, also naming the screen's entity.
    pub(crate) title: &'static str,
    /// Sections over the player's inventory, container [`Self::PLAYER`], the player's
    /// crafting grid, container [`Self::GRID`], and the opened block's, container
    /// [`Self::BLOCK`]. A result section is followed by its grid's section, and the panel
    /// draws the two in one row.
    pub(crate) sections: &'static [Section],
    /// Translation keys of the headings above sections, by section.
    headings: &'static [(usize, &'static str)],
    /// Translation keys naming the empty cells of sections, such as the off hand, by section.
    hints: &'static [(usize, &'static str)],
    /// Whether the first three sections are a furnace's ingredient, fuel and result, which
    /// the panel draws in one row with the flame and the progress arrow, like vanilla
    /// furnace screen.
    pub(crate) furnace: bool,
}

/// Sections of [`MenuLayout::INVENTORY`], in display order.
enum InventorySection {
    Result,
    #[expect(
        dead_code,
        reason = "named by no route or text, it still holds its place"
    )]
    Grid,
    Offhand,
    Storage,
    Hotbar,
}

/// Sections of [`MenuLayout::CRAFTING`], in display order.
enum CraftingSection {
    #[expect(
        dead_code,
        reason = "named by no route or text, it still holds its place"
    )]
    Result,
    Grid,
    Storage,
    Hotbar,
}

/// Sections of [`MenuLayout::CHEST`], in display order.
enum ChestSection {
    Chest,
    Storage,
    Hotbar,
}

/// Sections of [`MenuLayout::FURNACE`], in display order; the first three form the furnace
/// row.
enum FurnaceSection {
    Ingredient,
    Fuel,
    #[expect(
        dead_code,
        reason = "named by no route or text, it still holds its place"
    )]
    Result,
    Storage,
    Hotbar,
}

impl MenuLayout {
    /// Every menu borrows the player's inventory first.
    pub(crate) const PLAYER: usize = 0;
    /// Every menu borrows the player's crafting grid second.
    pub(crate) const GRID: usize = 1;
    /// A block's menu borrows the block's container third.
    pub(crate) const BLOCK: usize = 2;

    /// The inventory screen, like vanilla `InventoryMenu`: the 2×2 crafting result and grid,
    /// the off hand, main storage and the hotbar. The result fills the hotbar from its right
    /// end and then main storage from its last slot; the grid and the off hand empty into
    /// main storage and then the hotbar; main storage and the hotbar shift-click into each
    /// other. No route leads into the off hand, which only the player fills.
    pub(crate) const INVENTORY: Self = {
        use InventorySection as S;
        Self {
            title: "menu.inventory",
            sections: &[
                Section {
                    container: Self::GRID,
                    cells: 0..4,
                    moves: &[QuickMove::any(&[&[
                        Route::from_end(S::Hotbar as usize),
                        Route::from_end(S::Storage as usize),
                    ]])],
                    kind: SectionKind::Result { width: 2 },
                },
                Section {
                    container: Self::GRID,
                    cells: 0..4,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: Inventory::OFFHAND..Inventory::SLOTS,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: Inventory::HOTBAR..Inventory::OFFHAND,
                    moves: &[QuickMove::any(&[&[Route::from_start(
                        S::Hotbar as usize,
                    )]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..Inventory::HOTBAR,
                    moves: &[QuickMove::any(&[&[Route::from_start(
                        S::Storage as usize,
                    )]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
            ],
            headings: &[
                (S::Result as usize, "menu.crafting"),
                (S::Hotbar as usize, "menu.hotbar"),
            ],
            hints: &[(S::Offhand as usize, "menu.offhand")],
            furnace: false,
        }
    };

    /// A crafting table's screen, like vanilla `CraftingMenu`: the inventory screen with a 3×3
    /// grid, where main storage and the hotbar shift-click into the grid first and into each
    /// other only when the grid takes nothing.
    pub(crate) const CRAFTING: Self = {
        use CraftingSection as S;
        Self {
            title: "menu.crafting",
            sections: &[
                Section {
                    container: Self::GRID,
                    cells: 0..Inventory::CRAFTING,
                    moves: &[QuickMove::any(&[&[
                        Route::from_end(S::Hotbar as usize),
                        Route::from_end(S::Storage as usize),
                    ]])],
                    kind: SectionKind::Result { width: 3 },
                },
                Section {
                    container: Self::GRID,
                    cells: 0..Inventory::CRAFTING,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: Inventory::HOTBAR..Inventory::OFFHAND,
                    moves: &[QuickMove::any(&[
                        &[Route::from_start(S::Grid as usize)],
                        &[Route::from_start(S::Hotbar as usize)],
                    ])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..Inventory::HOTBAR,
                    moves: &[QuickMove::any(&[
                        &[Route::from_start(S::Grid as usize)],
                        &[Route::from_start(S::Storage as usize)],
                    ])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
            ],
            headings: &[
                (S::Storage as usize, "menu.inventory"),
                (S::Hotbar as usize, "menu.hotbar"),
            ],
            hints: &[],
            furnace: false,
        }
    };

    /// A chest's screen, like vanilla `ChestMenu`: the chest shift-clicks into the hotbar from
    /// its right end and then main storage from its last slot, and both fill the chest from
    /// its first slot.
    pub(crate) const CHEST: Self = {
        use ChestSection as S;
        Self {
            title: "menu.chest",
            sections: &[
                Section {
                    container: Self::BLOCK,
                    cells: 0..voxel_world::CHEST_SLOTS,
                    moves: &[QuickMove::any(&[&[
                        Route::from_end(S::Hotbar as usize),
                        Route::from_end(S::Storage as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: Inventory::HOTBAR..Inventory::OFFHAND,
                    moves: &[QuickMove::any(&[&[Route::from_start(
                        S::Chest as usize,
                    )]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..Inventory::HOTBAR,
                    moves: &[QuickMove::any(&[&[Route::from_start(
                        S::Chest as usize,
                    )]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
            ],
            headings: &[
                (S::Storage as usize, "menu.inventory"),
                (S::Hotbar as usize, "menu.hotbar"),
            ],
            hints: &[],
            furnace: false,
        }
    };

    /// A furnace's screen, like vanilla `FurnaceMenu`: the ingredient, the fuel slot that
    /// takes only fuel and the result that only gives, then main storage and the hotbar. The
    /// furnace's slots shift-click into main storage and then the hotbar, the result into the
    /// hotbar from its right end first. The player's stacks go by kind: what smelts only to
    /// the ingredient, other fuel only to the fuel slot, anything else between main storage
    /// and the hotbar.
    pub(crate) const FURNACE: Self = {
        use FurnaceSection as S;
        // The player's stacks that smelt or burn go into the furnace by kind.
        const SMELT: QuickMove = QuickMove {
            when: ItemFilter::Smeltable,
            routes: &[&[Route::from_start(S::Ingredient as usize)]],
        };
        const FUEL: QuickMove = QuickMove {
            when: ItemFilter::Fuel,
            routes: &[&[Route::from_start(S::Fuel as usize)]],
        };
        Self {
            title: "menu.furnace",
            sections: &[
                Section {
                    container: Self::BLOCK,
                    cells: 0..1,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::BLOCK,
                    cells: 1..2,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Fuel),
                },
                Section {
                    container: Self::BLOCK,
                    cells: 2..3,
                    moves: &[QuickMove::any(&[&[
                        Route::from_end(S::Hotbar as usize),
                        Route::from_end(S::Storage as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Nothing),
                },
                Section {
                    container: Self::PLAYER,
                    cells: Inventory::HOTBAR..Inventory::OFFHAND,
                    moves: &[
                        SMELT,
                        FUEL,
                        QuickMove::any(&[&[Route::from_start(
                            S::Hotbar as usize,
                        )]]),
                    ],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..Inventory::HOTBAR,
                    moves: &[
                        SMELT,
                        FUEL,
                        QuickMove::any(&[&[Route::from_start(
                            S::Storage as usize,
                        )]]),
                    ],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
            ],
            headings: &[
                (S::Storage as usize, "menu.inventory"),
                (S::Hotbar as usize, "menu.hotbar"),
            ],
            hints: &[],
            furnace: true,
        }
    };

    /// Translation key of the heading above section `index`, if it has one.
    pub(crate) fn heading(&self, index: usize) -> Option<&'static str> {
        Self::named(self.headings, index)
    }

    /// Translation key naming an empty cell of section `index`, if its cells have a purpose
    /// worth naming, such as the off hand.
    pub(crate) fn hint(&self, index: usize) -> Option<&'static str> {
        Self::named(self.hints, index)
    }

    /// The text `names` gives section `index`.
    fn named(
        names: &[(usize, &'static str)],
        index: usize,
    ) -> Option<&'static str> {
        names
            .iter()
            .find_map(|&(section, key)| (section == index).then_some(key))
    }

    /// The menu slot of the player's `index`th hotbar slot, which number keys swap with.
    pub(crate) fn hotbar(&self, index: usize) -> Option<MenuSlot> {
        let section = self.sections.iter().position(|section| {
            section.container == Self::PLAYER
                && section.cells == (0..Inventory::HOTBAR)
        })?;
        (index < Inventory::HOTBAR).then_some(MenuSlot { section, index })
    }

    /// The menu slot of the player's off hand, which F swaps with; only the inventory screen
    /// shows it.
    pub(crate) fn offhand(&self) -> Option<MenuSlot> {
        let section = self.sections.iter().position(|section| {
            section.container == Self::PLAYER
                && section.cells == (Inventory::OFFHAND..Inventory::SLOTS)
        })?;
        Some(MenuSlot { section, index: 0 })
    }
}
