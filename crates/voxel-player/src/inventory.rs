//! Survival inventory layout and player-specific pickup feedback.
use bevy::prelude::*;
use voxel_world::DroppedItem;

use crate::{CameraMode, PhysicsPos, Player};
use voxel_inventory::{Container, Item, ItemStack, TransferAmount};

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
    pub fn collect_one(&mut self, item: Item) -> bool {
        self.slots.collect_one(item)
    }

    /// Transfers nearby ground stacks after both player and item physics have advanced.
    pub(crate) fn pick_up(
        mut commands: Commands<'_, '_>,
        mode: Res<'_, CameraMode>,
        player: Single<'_, '_, &PhysicsPos, With<Player>>,
        mut inventory: ResMut<'_, Self>,
        mut drops: Query<'_, '_, (Entity, &mut DroppedItem)>,
        mut full: MessageWriter<'_, InventoryFull>,
    ) {
        if *mode != CameraMode::Player {
            return;
        }
        let body = player.body();
        for (entity, mut item) in &mut drops {
            let center = item.position();
            if !item.ready()
                || center.distance_squared(center.clamp(body.min, body.max))
                    > 1.4 * 1.4
            {
                continue;
            }
            if item.collect_into(&mut inventory.bypass_change_detection().slots)
                > 0
            {
                inventory.set_changed();
            }
            if item.stack().count == 0 {
                commands.entity(entity).despawn();
            } else {
                full.write(InventoryFull);
            }
        }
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

/// Signals that some items within pickup reach did not fit.
#[derive(Message)]
pub(crate) struct InventoryFull;
