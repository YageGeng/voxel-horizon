//! Survival inventory layout and player-specific pickup feedback.
use bevy::prelude::*;
use voxel_world::DroppedItem;

use crate::{CameraMode, PhysicsPos, Player};
use voxel_inventory::{Container, Item, ItemStack};

/// The first nine cells form the hotbar and precede main storage in pickup order.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    /// Storage shared by the HUD, player interactions and menus of other containers.
    pub slots: Container<{ Self::SLOTS }>,
    /// The stack an open menu's pointer carries; closing the menu puts it back into `slots`.
    pub carried: Option<ItemStack>,
    /// The crafting grid: a crafting table shows all nine cells in rows of three, and the
    /// inventory screen uses cells `0..4` as its own 2×2. Closing a menu empties it into
    /// `slots`, like the carried stack, so the two never share cells.
    pub crafting: Container<{ Self::CRAFTING }>,
}

impl Inventory {
    pub const HOTBAR: usize = voxel_assets::Hotbar::SLOTS;
    pub const SLOTS: usize = Self::HOTBAR * 4;
    /// Cells of the crafting grid, a crafting table's 3×3.
    pub const CRAFTING: usize = 9;

    /// Returns the stack at a player hotbar or storage index.
    pub fn stack(&self, slot: usize) -> Option<ItemStack> {
        self.slots.stack(slot)
    }

    /// The item in the selected hotbar slot, if any.
    #[must_use]
    pub fn selected(&self, selection: &crate::HotbarSelection) -> Option<Item> {
        self.stack(selection.index()).map(|stack| stack.item)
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
}

/// Signals that some items within pickup reach did not fit.
#[derive(Message)]
pub(crate) struct InventoryFull;
