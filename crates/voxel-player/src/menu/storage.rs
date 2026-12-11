//! The open menu's live containers and the storage slots its cells show.
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::Recipes;
use voxel_inventory::{
    Container, ContainerMenu, ItemStack, RecipeBook, Section, SectionKind,
};
use voxel_world::{CHEST_SLOTS, Chests, Furnaces};

use super::{MenuBlock, MenuLayout};
use crate::Inventory;
use crate::LocalPlayer;

/// Where a cell's stack lives: the same local slot number can occur in the player's bag, its
/// crafting grid and the opened block's container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Player(usize),
    Grid(usize),
    /// A slot of the opened block, such as a chest or a furnace.
    Block(usize),
    /// What a result section's grid cells craft; it stores nothing.
    Result(&'static Section),
}

impl Slot {
    /// The storage slot `cell` of the container behind `section`.
    pub(crate) const fn at(section: &'static Section, cell: usize) -> Self {
        match (section.kind, section.container) {
            (SectionKind::Result { .. }, _) => Self::Result(section),
            (SectionKind::Slots(_), MenuLayout::PLAYER) => Self::Player(cell),
            (SectionKind::Slots(_), MenuLayout::GRID) => Self::Grid(cell),
            (SectionKind::Slots(_), _) => Self::Block(cell),
        }
    }
}

/// Read access to every store a cell can show, for UI code: the player's bag and crafting
/// grid, the world's chests and furnaces and the recipes results craft with.
#[derive(SystemParam)]
pub(crate) struct SlotStores<'w, 's> {
    inventory: Single<'w, 's, Ref<'static, Inventory>, With<LocalPlayer>>,
    chests: Res<'w, Chests>,
    furnaces: Res<'w, Furnaces>,
    /// Absent while content loads.
    recipes: Option<Res<'w, Recipes>>,
}

impl SlotStores<'_, '_> {
    /// The stack `slot` shows in the menu of `block`; a result shows what the grid crafts.
    pub(crate) fn stack(
        &self,
        slot: Slot,
        block: Option<MenuBlock>,
    ) -> Option<ItemStack> {
        match slot {
            Slot::Player(index) => self.inventory.stack(index),
            Slot::Grid(index) => self.inventory.crafting.stack(index),
            Slot::Block(index) => match block? {
                MenuBlock::Chest(id) => self.chests.get(id)?.stack(index),
                MenuBlock::Furnace(id) => {
                    self.furnaces.get(id)?.slots.stack(index)
                },
                MenuBlock::CraftingTable(_) => None,
            },
            Slot::Result(section) => section.crafted(
                &self.recipes.as_deref()?.0,
                self.inventory.crafting.as_ref(),
            ),
        }
    }

    /// Whether what cells in the menu of `block` show may have changed since the system
    /// last ran.
    pub(crate) fn is_changed(&self, block: Option<MenuBlock>) -> bool {
        let stored = match block {
            Some(MenuBlock::Chest(_)) => self.chests.is_changed(),
            Some(MenuBlock::Furnace(_)) => self.furnaces.is_changed(),
            Some(MenuBlock::CraftingTable(_)) | None => false,
        };
        stored
            || self.inventory.is_changed()
            || self.recipes.as_ref().is_some_and(Res::is_changed)
    }
}

/// Write access to the storage of the blocks whose menus open.
#[derive(SystemParam)]
pub(crate) struct BlockStores<'w> {
    chests: ResMut<'w, Chests>,
    furnaces: ResMut<'w, Furnaces>,
}

impl BlockStores<'_> {
    /// The container of `block`'s menu while its exact installation stands; `None` for a
    /// block that stores nothing.
    pub(crate) fn slots(&mut self, block: MenuBlock) -> Option<BlockSlots<'_>> {
        match block {
            MenuBlock::Chest(id) => self
                .chests
                .reborrow()
                .filter_map_unchanged(|chests| chests.get_mut(id))
                .map(BlockSlots::Chest),
            MenuBlock::Furnace(id) => self
                .furnaces
                .reborrow()
                .filter_map_unchanged(|furnaces| furnaces.get_mut(id))
                .map(|furnace| {
                    BlockSlots::Furnace(
                        furnace.map_unchanged(|furnace| &mut furnace.slots),
                    )
                }),
            MenuBlock::CraftingTable(_) => None,
        }
    }
}

/// The opened block's container, as the menu borrows it.
pub(crate) enum BlockSlots<'a> {
    Chest(Mut<'a, Container<CHEST_SLOTS>>),
    Furnace(Mut<'a, Container<3>>),
}

/// The containers of the open menu: the player's inventory with its crafting grid and
/// carried stack and, in a block's menu, only the block of the validated open session.
pub(crate) struct MenuStorage<'a> {
    pub(super) layout: &'static MenuLayout,
    pub(super) player: Mut<'a, Inventory>,
    pub(super) block: Option<BlockSlots<'a>>,
    /// What result sections craft with and fuel slots burn; absent until content loads.
    pub(super) recipes: Option<&'a RecipeBook>,
}

impl MenuStorage<'_> {
    /// Runs `action` on the menu over these containers and dirties only the containers it
    /// changed, so a click that moves nothing resaves nothing.
    pub(super) fn act<R>(
        &mut self,
        action: impl FnOnce(&mut ContainerMenu<'_>) -> R,
    ) -> R {
        let bag = Inventory::clone(&self.player);
        let player = self.player.bypass_change_detection();
        let mut menu =
            ContainerMenu::new(self.layout.sections, &mut player.carried)
                .with(&mut player.slots)
                .with(&mut player.crafting);
        if let Some(recipes) = self.recipes {
            menu = menu.recipes(recipes);
        }
        let result = match self.block.as_mut() {
            None => action(&mut menu),
            Some(BlockSlots::Chest(chest)) => Self::act_on(menu, chest, action),
            Some(BlockSlots::Furnace(slots)) => {
                Self::act_on(menu, slots, action)
            },
        };
        if *self.player != bag {
            self.player.set_changed();
        }
        result
    }

    /// Runs `action` on `menu` with `block` as its next container, dirtying `block` only if
    /// the action changed it.
    fn act_on<const N: usize, R>(
        menu: ContainerMenu<'_>,
        block: &mut Mut<'_, Container<N>>,
        action: impl FnOnce(&mut ContainerMenu<'_>) -> R,
    ) -> R {
        let before = Container::clone(block);
        let result = action(&mut menu.with(block.bypass_change_detection()));
        if **block != before {
            block.set_changed();
        }
        result
    }
}
