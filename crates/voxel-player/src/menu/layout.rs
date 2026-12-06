//! The menus the player opens: which slots each shows, cut into sections, and where a
//! shift-click sends them. A new container block declares its layout here and reuses every
//! click, drag and shortcut of the menu.
use voxel_inventory::{MenuSlot, Route, Section};

use crate::Inventory;

/// One screen: its title, its sections in display order and the heading above each.
pub(crate) struct MenuLayout {
    /// Translation key of the screen title, also naming the screen's entity.
    pub(crate) title: &'static str,
    /// Sections over the player's inventory, container [`Self::PLAYER`], and the opened
    /// block's, container [`Self::BLOCK`].
    pub(crate) sections: &'static [Section],
    /// Translation key of the heading above each section, if it has one.
    pub(crate) headings: &'static [Option<&'static str>],
}

impl MenuLayout {
    /// Every menu borrows the player's inventory first.
    pub(crate) const PLAYER: usize = 0;
    /// A block's menu borrows the block's container second.
    pub(crate) const BLOCK: usize = 1;

    /// The inventory screen, like Java's `InventoryMenu`: main storage and the hotbar, each
    /// shift-clicking into the other from its first slot.
    pub(crate) const INVENTORY: Self = Self {
        title: "menu.inventory",
        sections: &[
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                routes: &[Route {
                    section: 1,
                    reverse: false,
                }],
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                routes: &[Route {
                    section: 0,
                    reverse: false,
                }],
            },
        ],
        headings: &[None, Some("menu.hotbar")],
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
                routes: &[
                    Route {
                        section: 2,
                        reverse: true,
                    },
                    Route {
                        section: 1,
                        reverse: true,
                    },
                ],
            },
            Section {
                container: Self::PLAYER,
                cells: Inventory::HOTBAR..Inventory::SLOTS,
                routes: &[Route {
                    section: 0,
                    reverse: false,
                }],
            },
            Section {
                container: Self::PLAYER,
                cells: 0..Inventory::HOTBAR,
                routes: &[Route {
                    section: 0,
                    reverse: false,
                }],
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
