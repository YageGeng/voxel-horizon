//! The open menu's live containers and the storage slots its cells show.
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::Recipes;
use voxel_inventory::{
    Container, ContainerMenu, ItemStack, RecipeBook, Section, SectionKind,
};
use voxel_world::{CHEST_SLOTS, ChestId, Chests};

use super::MenuLayout;
use crate::Inventory;

/// Where a cell's stack lives: the same local slot number can occur in the player's bag, its
/// crafting grid and an open chest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Player(usize),
    Grid(usize),
    Chest(usize),
    /// What a result section's grid cells craft; it stores nothing.
    Result(&'static Section),
}

impl Slot {
    /// The storage slot `cell` of the container behind `section`.
    pub(crate) const fn at(section: &'static Section, cell: usize) -> Self {
        match (section.kind, section.container) {
            (SectionKind::Result { .. }, _) => Self::Result(section),
            (SectionKind::Slots, MenuLayout::PLAYER) => Self::Player(cell),
            (SectionKind::Slots, MenuLayout::GRID) => Self::Grid(cell),
            (SectionKind::Slots, _) => Self::Chest(cell),
        }
    }
}

/// Read access to every store a cell can show, for UI code: the player's bag and crafting
/// grid, the world's chests and the recipes results craft with.
#[derive(SystemParam)]
pub(crate) struct SlotStores<'w> {
    pub(crate) inventory: Res<'w, Inventory>,
    chests: Res<'w, Chests>,
    /// Absent while content loads.
    recipes: Option<Res<'w, Recipes>>,
}

impl SlotStores<'_> {
    /// The stack `slot` shows beside the open `chest`; a result shows what the grid crafts.
    pub(crate) fn stack(
        &self,
        slot: Slot,
        chest: Option<ChestId>,
    ) -> Option<ItemStack> {
        match slot {
            Slot::Player(index) => self.inventory.stack(index),
            Slot::Grid(index) => self.inventory.crafting.stack(index),
            Slot::Chest(index) => self.chests.get(chest?)?.stack(index),
            Slot::Result(section) => section.crafted(
                &self.recipes.as_deref()?.0,
                self.inventory.crafting.as_ref(),
            ),
        }
    }

    /// Whether what cells beside the open `chest` show may have changed since the system
    /// last ran.
    pub(crate) fn is_changed(&self, chest: Option<ChestId>) -> bool {
        self.inventory.is_changed()
            || chest.is_some() && self.chests.is_changed()
            || self.recipes.as_ref().is_some_and(Res::is_changed)
    }
}

/// The containers of the open menu: the player's inventory with its crafting grid and
/// carried stack and, in a chest's menu, only the chest of the validated open session.
pub(crate) struct MenuStorage<'a> {
    pub(super) layout: &'static MenuLayout,
    pub(super) player: Mut<'a, Inventory>,
    pub(super) chest: Option<Mut<'a, Container<CHEST_SLOTS>>>,
    /// What result sections craft with; absent until content loads.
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
        let chest = self.chest.as_deref().cloned();
        let player = self.player.bypass_change_detection();
        let mut menu =
            ContainerMenu::new(self.layout.sections, &mut player.carried)
                .with(&mut player.slots)
                .with(&mut player.crafting);
        if let Some(recipes) = self.recipes {
            menu = menu.crafting(recipes);
        }
        if let Some(block) = self.chest.as_mut() {
            menu = menu.with(block.bypass_change_detection());
        }
        let result = action(&mut menu);
        if *self.player != bag {
            self.player.set_changed();
        }
        if let (Some(block), Some(before)) = (self.chest.as_mut(), chest)
            && **block != before
        {
            block.set_changed();
        }
        result
    }
}
