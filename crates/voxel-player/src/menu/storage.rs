//! Addresses and live storage used by a single inventory input batch.
use bevy::prelude::*;
use voxel_inventory::{Container, ItemStack, TransferAmount};
use voxel_world::CHEST_SLOTS;

use crate::Inventory;

/// The same local slot number can occur on either side of an open chest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Player(usize),
    Chest(usize),
}

impl Slot {
    /// Reads a slot without exposing mutable stacks to input or UI code.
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

/// Only the chest belonging to the validated open session can participate in a transfer.
pub(crate) struct MenuStorage<'a> {
    pub(super) player: Mut<'a, Inventory>,
    pub(super) chest: Option<Mut<'a, Container<CHEST_SLOTS>>>,
}

impl MenuStorage<'_> {
    /// Snapshots a slot before a gesture or physical throw.
    pub(crate) fn stack(&self, slot: Slot) -> Option<ItemStack> {
        slot.stack(&self.player, self.chest.as_deref())
    }

    /// Transfers through the container API and dirties just the affected inventories on success.
    pub(super) fn transfer(
        &mut self,
        from: Slot,
        to: Slot,
        amount: TransferAmount,
    ) -> bool {
        let player = &mut self.player.bypass_change_detection().slots;
        let chest = self.chest.as_mut().map(|c| c.bypass_change_detection());
        let moved = match (from, to, chest) {
            (Slot::Player(a), Slot::Player(b), _) => {
                player.transfer_within(a, b, amount)
            }
            (Slot::Chest(a), Slot::Chest(b), Some(c)) => {
                c.transfer_within(a, b, amount)
            }
            (Slot::Player(a), Slot::Chest(b), Some(c)) => {
                player.transfer_to(a, c, b, amount)
            }
            (Slot::Chest(a), Slot::Player(b), Some(c)) => {
                c.transfer_to(a, player, b, amount)
            }
            _ => false,
        };
        if moved {
            if matches!(from, Slot::Player(_)) || matches!(to, Slot::Player(_))
            {
                self.player.set_changed();
            }
            if (matches!(from, Slot::Chest(_)) || matches!(to, Slot::Chest(_)))
                && let Some(c) = &mut self.chest
            {
                c.set_changed();
            }
        }
        moved
    }

    /// Removes a confirmed throw from its original container.
    pub(crate) fn take(
        &mut self,
        slot: Slot,
        amount: TransferAmount,
    ) -> Option<ItemStack> {
        match slot {
            Slot::Player(i) => self.player.slots.take(i, amount),
            Slot::Chest(i) => self.chest.as_mut()?.take(i, amount),
        }
    }
}
