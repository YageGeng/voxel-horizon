//! The open menu's live containers and the storage slots its cells show.
use bevy::prelude::*;
use voxel_inventory::{Container, ContainerMenu, ItemStack, Section};
use voxel_world::CHEST_SLOTS;

use super::MenuLayout;
use crate::Inventory;

/// Where a cell's stack lives: the same local slot number can occur on either side of an
/// open chest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Player(usize),
    Chest(usize),
}

impl Slot {
    /// The storage slot `cell` of the container behind `section`.
    pub(crate) const fn at(section: &Section, cell: usize) -> Self {
        if section.container == MenuLayout::PLAYER {
            Self::Player(cell)
        } else {
            Self::Chest(cell)
        }
    }

    /// Reads a slot without exposing mutable stacks to UI code.
    pub(crate) fn stack(
        self,
        player: &Inventory,
        chest: Option<&Container<CHEST_SLOTS>>,
    ) -> Option<ItemStack> {
        match self {
            Self::Player(index) => player.stack(index),
            Self::Chest(index) => chest?.stack(index),
        }
    }
}

/// The containers of the open menu: the player's inventory with its carried stack and, in a
/// chest's menu, only the chest of the validated open session.
pub(crate) struct MenuStorage<'a> {
    pub(super) layout: &'static MenuLayout,
    pub(super) player: Mut<'a, Inventory>,
    pub(super) chest: Option<Mut<'a, Container<CHEST_SLOTS>>>,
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
                .with(&mut player.slots);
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
