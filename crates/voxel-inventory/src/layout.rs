//! The menus the player opens: which slots each shows, cut into sections, what each takes,
//! and where a shift-click sends them. A new container block declares its layout here and reuses every
//! click, drag and shortcut of the menu. Each screen names its sections with an enum in
//! display order, so routes and headings refer to sections by name, not by position.
use crate::{ItemFilter, MenuSlot, QuickMove, Route, Section, SectionKind};

use serde::{Deserialize, Serialize};

/// One screen: its title, its sections in display order and the text naming them.
pub struct MenuLayout {
    /// Identifies the slot address space and presentation for this layout.
    pub kind: ContainerKind,
    /// Sections over the player's inventory, container [`Self::PLAYER`], the player's
    /// crafting grid, container [`Self::GRID`], and the opened block's, container
    /// [`Self::BLOCK`]. A result section is followed by its grid's section, and the panel
    /// draws the two in one row.
    pub sections: &'static [Section],
    /// Translation keys of the headings above sections, by section.
    headings: &'static [(usize, &'static str)],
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
    pub const PLAYER: usize = 0;
    /// Every menu borrows the player's crafting grid second.
    pub const GRID: usize = 1;
    /// A block's menu borrows the block's container third.
    pub const BLOCK: usize = 2;

    /// The inventory screen, like vanilla `InventoryMenu`: the 2×2 crafting result and grid,
    /// the off hand, main storage and the hotbar. The result fills the hotbar from its right
    /// end and then main storage from its last slot; the grid and the off hand empty into
    /// main storage and then the hotbar; main storage and the hotbar shift-click into each
    /// other. No route leads into the off hand, which only the player fills.
    pub const INVENTORY: Self = {
        use InventorySection as S;
        Self {
            kind: ContainerKind::PlayerInventory,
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
                    cells: OFFHAND..crate::PLAYER_INVENTORY_SLOTS,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: HOTBAR_SLOTS..OFFHAND,
                    moves: &[QuickMove::any(&[&[Route::from_start(
                        S::Hotbar as usize,
                    )]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..HOTBAR_SLOTS,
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
        }
    };

    /// A crafting table's screen, like vanilla `CraftingMenu`: the inventory screen with a 3×3
    /// grid, where main storage and the hotbar shift-click into the grid first and into each
    /// other only when the grid takes nothing.
    pub const CRAFTING: Self = {
        use CraftingSection as S;
        Self {
            kind: ContainerKind::CraftingTable,
            sections: &[
                Section {
                    container: Self::GRID,
                    cells: 0..9,
                    moves: &[QuickMove::any(&[&[
                        Route::from_end(S::Hotbar as usize),
                        Route::from_end(S::Storage as usize),
                    ]])],
                    kind: SectionKind::Result { width: 3 },
                },
                Section {
                    container: Self::GRID,
                    cells: 0..9,
                    moves: &[QuickMove::any(&[&[
                        Route::from_start(S::Storage as usize),
                        Route::from_start(S::Hotbar as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: HOTBAR_SLOTS..OFFHAND,
                    moves: &[QuickMove::any(&[
                        &[Route::from_start(S::Grid as usize)],
                        &[Route::from_start(S::Hotbar as usize)],
                    ])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..HOTBAR_SLOTS,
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
        }
    };

    /// A chest's screen, like vanilla `ChestMenu`: the chest shift-clicks into the hotbar from
    /// its right end and then main storage from its last slot, and both fill the chest from
    /// its first slot.
    pub const CHEST: Self = {
        use ChestSection as S;
        Self {
            kind: ContainerKind::Chest,
            sections: &[
                Section {
                    container: Self::BLOCK,
                    cells: 0..CHEST_SLOTS,
                    moves: &[QuickMove::any(&[&[
                        Route::from_end(S::Hotbar as usize),
                        Route::from_end(S::Storage as usize),
                    ]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: HOTBAR_SLOTS..OFFHAND,
                    moves: &[QuickMove::any(&[&[Route::from_start(
                        S::Chest as usize,
                    )]])],
                    kind: SectionKind::Slots(ItemFilter::Any),
                },
                Section {
                    container: Self::PLAYER,
                    cells: 0..HOTBAR_SLOTS,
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
        }
    };

    /// A furnace's screen, like vanilla `FurnaceMenu`: the ingredient, the fuel slot that
    /// takes only fuel and the result that only gives, then main storage and the hotbar. The
    /// furnace's slots shift-click into main storage and then the hotbar, the result into the
    /// hotbar from its right end first. The player's stacks go by kind: what smelts only to
    /// the ingredient, other fuel only to the fuel slot, anything else between main storage
    /// and the hotbar.
    pub const FURNACE: Self = {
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
            kind: ContainerKind::Furnace,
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
                    cells: HOTBAR_SLOTS..OFFHAND,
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
                    cells: 0..HOTBAR_SLOTS,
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
        }
    };

    /// Translation key of the heading above section `index`, if it has one.
    pub fn heading(&self, index: usize) -> Option<&'static str> {
        Self::named(self.headings, index)
    }

    /// Translation key naming an empty cell of section `index`, if its cells have a purpose
    /// worth naming, such as the off hand.
    pub fn hint(&self, index: usize) -> Option<&'static str> {
        (self.kind == ContainerKind::PlayerInventory
            && index == InventorySection::Offhand as usize)
            .then_some("menu.offhand")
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
    pub fn hotbar(&self, index: usize) -> Option<MenuSlot> {
        let section = self.sections.iter().position(|section| {
            section.container == Self::PLAYER
                && section.cells == (0..HOTBAR_SLOTS)
        })?;
        (index < HOTBAR_SLOTS).then_some(MenuSlot { section, index })
    }

    /// The menu slot of the player's off hand, which F swaps with; only the inventory screen
    /// shows it.
    pub fn offhand(&self) -> Option<MenuSlot> {
        let section = self.sections.iter().position(|section| {
            section.container == Self::PLAYER
                && section.cells == (OFFHAND..crate::PLAYER_INVENTORY_SLOTS)
        })?;
        Some(MenuSlot { section, index: 0 })
    }
}

/// Capacity shared by chest storage and its screen.
pub const CHEST_SLOTS: usize = 27;
/// Number of player storage cells directly selected during play.
pub const HOTBAR_SLOTS: usize = 9;
/// Final inventory cell, excluded from automatic pickup and settlement.
pub const OFFHAND: usize = crate::PLAYER_INVENTORY_SLOTS - 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ContainerKind {
    Chest,
    Furnace,
    CraftingTable,
    PlayerInventory,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ContainerSlot {
    Player(u8),
    Carried,
    Chest(u8),
    Furnace(u8),
    CraftingGrid(u8),
    CraftingOutput,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ContainerOp {
    Click(ContainerSlot),
    Swap(ContainerSlot, ContainerSlot),
    Half(ContainerSlot),
    QuickMove(ContainerSlot),
    Craft { all: bool },
    DropCarried { all: bool },
}

impl ContainerKind {
    /// Provides the translation key used for this inventory panel.
    pub const fn title(self) -> &'static str {
        match self {
            Self::PlayerInventory => "menu.inventory",
            Self::CraftingTable => "menu.crafting",
            Self::Chest => "menu.chest",
            Self::Furnace => "menu.furnace",
        }
    }

    /// Returns the common slot filters and routing rules used on both sides.
    pub const fn layout(self) -> &'static MenuLayout {
        match self {
            Self::Chest => &MenuLayout::CHEST,
            Self::Furnace => &MenuLayout::FURNACE,
            Self::CraftingTable => &MenuLayout::CRAFTING,
            Self::PlayerInventory => &MenuLayout::INVENTORY,
        }
    }

    /// Names a visible cell by its storage domain, including virtual crafting output.
    pub fn address(self, slot: MenuSlot) -> Option<ContainerSlot> {
        let section = self.layout().sections.get(slot.section)?;
        if matches!(section.kind, SectionKind::Result { .. }) {
            return (slot.index == 0).then_some(ContainerSlot::CraftingOutput);
        }
        let index = u8::try_from(section.container_slot(slot.index)?).ok()?;
        match section.container {
            MenuLayout::PLAYER => Some(ContainerSlot::Player(index)),
            MenuLayout::GRID => Some(ContainerSlot::CraftingGrid(index)),
            MenuLayout::BLOCK if self == Self::Chest => {
                Some(ContainerSlot::Chest(index))
            },
            MenuLayout::BLOCK if self == Self::Furnace => {
                Some(ContainerSlot::Furnace(index))
            },
            _ => None,
        }
    }

    /// Resolves only addresses exposed by this layout, including its grid size.
    pub fn slot(self, address: ContainerSlot) -> Option<MenuSlot> {
        self.layout()
            .sections
            .iter()
            .enumerate()
            .find_map(|(section, rule)| {
                let index = match (address, rule.kind) {
                    (
                        ContainerSlot::CraftingOutput,
                        SectionKind::Result { .. },
                    ) => 0,
                    (
                        ContainerSlot::Player(i)
                        | ContainerSlot::Chest(i)
                        | ContainerSlot::Furnace(i)
                        | ContainerSlot::CraftingGrid(i),
                        SectionKind::Slots(_),
                    ) => usize::from(i).checked_sub(rule.cells.start)?,
                    _ => return None,
                };
                let slot = MenuSlot { section, index };
                (self.address(slot) == Some(address)).then_some(slot)
            })
    }
}
