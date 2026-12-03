//! Inventory operations that depend on the physical player and currently loaded terrain.
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_inventory::TransferAmount;
use voxel_world::{DroppedItem, ReadVoxels, VoxelReader};

use super::{MenuStorage, Slot};
use crate::{Look, PhysicsPos, Player};

/// Resolves reach and drop clearance against the same physical player and world view.
#[derive(SystemParam)]
pub(super) struct InventoryPlayer<'w, 's> {
    players: Query<'w, 's, (&'static PhysicsPos, &'static Look), With<Player>>,
    world: VoxelReader<'w, 's>,
    commands: Commands<'w, 's>,
}

impl InventoryPlayer<'_, '_> {
    /// Uses the same selection boxes and reach as a world click, even after the player moves.
    pub(super) fn can_reach(&self, chest: voxel_world::ChestId) -> bool {
        let Ok((player, _)) = self.players.single() else {
            return false;
        };
        let cell = chest.cell();
        let Some(state) = self.world.block(cell) else {
            return false;
        };
        let registry = self.world.registry();
        let local_eye =
            player.curr + Vec3::Y * Player::EYE_HEIGHT - cell.as_vec3();
        registry.is_chest(state)
            && registry.state(state).selection.iter().any(|b| {
                local_eye.distance_squared(local_eye.clamp(b.min, b.max))
                    <= crate::Target::REACH.powi(2)
            })
    }

    /// Charges one slot only after both its contents and the launch volume are known to be valid.
    pub(super) fn launch(
        &mut self,
        storage: &mut MenuStorage<'_>,
        slot: Slot,
        amount: TransferAmount,
    ) {
        let Some(source) = storage.stack(slot) else {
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

        let removed = storage.take(slot, amount);
        debug_assert_eq!(removed, Some(item.stack()));
        tracing::debug!(
            "threw {} of item {} from slot {:?}",
            item.stack().count,
            source.item.id(),
            slot
        );
        item.spawn(&mut self.commands);
    }
}
