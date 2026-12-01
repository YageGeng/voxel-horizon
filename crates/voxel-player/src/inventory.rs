//! Survival inventory layout and player-specific pickup feedback.
use bevy::prelude::{Message, Resource};
use voxel_inventory::{Container, ItemStack, TransferAmount};

/// The first nine cells form the hotbar and precede main storage in pickup order.
#[derive(Resource, Debug, Default)]
pub struct Inventory {
    /// Storage shared by the HUD, player interactions and transfers to other containers.
    pub slots: Container<{ Self::SLOTS }>,
}

impl Inventory {
    pub const HOTBAR: usize = voxel_assets::Hotbar::SLOTS;
    pub const SLOTS: usize = Self::HOTBAR * 4;

    /// Returns the stack at a player hotbar or storage index.
    pub fn stack(&self, slot: usize) -> Option<ItemStack> {
        self.slots.stack(slot)
    }

    /// Fills existing stacks first, preferring hotbar cells within each pickup pass.
    pub fn collect_one(&mut self, block: u16) -> bool {
        self.slots.collect_one(block)
    }

    /// Transfers between player cells and reports whether any items moved.
    pub fn transfer(
        &mut self,
        from: usize,
        to: usize,
        amount: TransferAmount,
    ) -> bool {
        self.slots.transfer_within(from, to, amount)
    }
}

/// Signals that a mining attempt could not fit its drop.
#[derive(Message)]
pub(crate) struct InventoryFull;
