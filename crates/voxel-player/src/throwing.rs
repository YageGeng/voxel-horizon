//! Keyboard chords and the transfer from a survival slot into a physical world stack.
use bevy::ecs::system::SystemParam;
use bevy::input::ButtonState;
use bevy::prelude::*;
use voxel_inventory::TransferAmount;
use voxel_world::{DroppedItem, ReadVoxels, VoxelReader};

use crate::{Inventory, Look, PhysicsPos, Player};

/// Tracks each Ctrl key in native event order so later releases cannot change a throw's size.
#[derive(Default)]
pub(crate) struct ThrowShortcut {
    left_ctrl: bool,
    right_ctrl: bool,
}

impl From<&ButtonInput<KeyCode>> for ThrowShortcut {
    /// Seeds the next input batch from physical keys when gameplay input is inactive.
    fn from(keys: &ButtonInput<KeyCode>) -> Self {
        Self {
            left_ctrl: keys.pressed(KeyCode::ControlLeft),
            right_ctrl: keys.pressed(KeyCode::ControlRight),
        }
    }
}

impl ThrowShortcut {
    /// Updates modifiers and emits one quantity for each physical Q press.
    pub(crate) fn read(
        &mut self,
        key: KeyCode,
        state: ButtonState,
    ) -> Option<TransferAmount> {
        let pressed = state.is_pressed();
        match key {
            KeyCode::ControlLeft => self.left_ctrl = pressed,
            KeyCode::ControlRight => self.right_ctrl = pressed,
            KeyCode::KeyQ if pressed => {
                return Some(if self.left_ctrl || self.right_ctrl {
                    TransferAmount::Stack
                } else {
                    TransferAmount::One
                });
            }
            _ => {}
        }
        None
    }
}

/// Reads the current physical player pose and terrain before committing a throw.
#[derive(SystemParam)]
pub(crate) struct PlayerThrow<'w, 's> {
    players: Query<'w, 's, (&'static PhysicsPos, &'static Look), With<Player>>,
    world: VoxelReader<'w, 's>,
    commands: Commands<'w, 's>,
}

impl PlayerThrow<'_, '_> {
    /// Charges one slot only after both its contents and the launch volume are known to be valid.
    pub(crate) fn launch(
        &mut self,
        bag: &mut ResMut<'_, Inventory>,
        slot: usize,
        amount: TransferAmount,
    ) {
        let Some(source) = bag.stack(slot) else {
            return;
        };
        let Ok((pos, look)) = self.players.single() else {
            return;
        };
        let Ok(direction) = Dir3::new(look.direction()) else {
            return;
        };
        let origin = pos.curr + Vec3::Y * (Player::EYE_HEIGHT - 0.2);
        let Some(item) = DroppedItem::thrown(
            amount.portion(source),
            origin,
            direction,
            &self.world.view(),
        ) else {
            return;
        };

        let removed = bag.slots.take(slot, amount);
        debug_assert_eq!(removed, Some(item.stack()));
        tracing::debug!(
            "threw {} of block {} from inventory slot {}",
            item.stack().count,
            source.block,
            slot
        );
        item.spawn(&mut self.commands);
    }
}
