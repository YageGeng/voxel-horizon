//! Survival inventory layout and player-specific pickup feedback.
use bevy::prelude::*;
use voxel_world::DroppedItem;

use crate::{CameraMode, LocalPlayer, PhysicsPos, Player};
use voxel_inventory::{Container, Item, ItemStack};

/// The first nine cells form the hotbar and precede main storage in pickup order; the last
/// cell is the off hand, which only the player fills.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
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
    /// The off-hand cell, right after the hotbar and main storage.
    pub const OFFHAND: usize = Self::HOTBAR * 4;
    /// The hotbar and main storage, the cells pickup may fill.
    pub const STORAGE: std::ops::Range<usize> = 0..Self::OFFHAND;
    pub const SLOTS: usize = voxel_inventory::PLAYER_INVENTORY_SLOTS;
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

    /// The cell `hand` holds: the selected hotbar slot or the off hand.
    #[must_use]
    pub const fn hand_slot(
        hand: crate::Hand,
        selection: &crate::HotbarSelection,
    ) -> usize {
        match hand {
            crate::Hand::Main => selection.index(),
            crate::Hand::Off => Self::OFFHAND,
        }
    }

    /// The item `hand` holds, if any.
    #[must_use]
    pub fn held(
        &self,
        hand: crate::Hand,
        selection: &crate::HotbarSelection,
    ) -> Option<Item> {
        self.stack(Self::hand_slot(hand, selection))
            .map(|stack| stack.item)
    }

    /// What the main and the off hand hold.
    #[must_use]
    pub fn hands(
        &self,
        selection: &crate::HotbarSelection,
    ) -> (Option<Item>, Option<Item>) {
        (
            self.held(crate::Hand::Main, selection),
            self.held(crate::Hand::Off, selection),
        )
    }

    /// Whether one `item` fits in the hotbar and main storage.
    #[must_use]
    pub fn room_for(&self, item: Item) -> bool {
        self.slots
            .clone()
            .insert_within(Self::STORAGE, ItemStack::new(item, 1))
            == 0
    }

    /// Fills existing stacks first, preferring hotbar cells within each pickup pass; the off
    /// hand is never filled.
    pub fn collect_one(&mut self, item: Item) -> bool {
        self.slots
            .insert_within(Self::STORAGE, ItemStack::new(item, 1))
            == 0
    }

    /// Transfers nearby ground stacks after both player and item physics have advanced.
    pub(crate) fn pick_up(
        mut commands: Commands<'_, '_>,
        mode: Res<'_, CameraMode>,
        mut players: Query<
            '_,
            '_,
            (&PhysicsPos, &mut Self, Has<LocalPlayer>),
            With<Player>,
        >,
        mut drops: Query<'_, '_, (Entity, &mut DroppedItem)>,
        mut full: MessageWriter<'_, InventoryFull>,
    ) {
        for (pos, mut inventory, local) in &mut players {
            if local && *mode != CameraMode::Player {
                continue;
            }
            let body = pos.body();
            for (entity, mut item) in &mut drops {
                let center = item.position();
                // A previous player in this step may have picked up the whole stack.
                if !item.ready()
                    || center.distance_squared(center.clamp(body.min, body.max))
                        > 1.4 * 1.4
                {
                    continue;
                }
                if item.collect_within(
                    &mut inventory.bypass_change_detection().slots,
                    Self::STORAGE,
                ) > 0
                {
                    inventory.set_changed();
                }
                if item.stack().count == 0 {
                    commands.entity(entity).despawn();
                } else if local {
                    full.write(InventoryFull);
                }
            }
        }
    }
}

/// Signals that some items within pickup reach did not fit.
#[derive(Message)]
pub(crate) struct InventoryFull;
