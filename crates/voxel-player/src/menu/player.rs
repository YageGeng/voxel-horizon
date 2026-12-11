//! Inventory operations that depend on the physical player and currently loaded terrain.
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_inventory::{ContainerMenu, MenuSlot, TransferAmount};
use voxel_world::{DroppedItem, ReadVoxels, VoxelReader};

use super::MenuBlock;
use crate::{ItemStack, LocalPlayer, Look, PhysicsPos, Player};

/// Resolves reach and drop clearance against the same physical player and world view.
#[derive(SystemParam)]
pub(crate) struct InventoryPlayer<'w, 's> {
    players:
        Query<'w, 's, (&'static PhysicsPos, &'static Look), With<LocalPlayer>>,
    world: VoxelReader<'w, 's>,
    commands: Commands<'w, 's>,
}

impl InventoryPlayer<'_, '_> {
    /// Whether `block` still stands and is within reach, by the same selection boxes and reach
    /// as a world click, even after the player moves.
    pub(super) fn can_reach(&self, block: MenuBlock) -> bool {
        let Ok((player, _)) = self.players.single() else {
            return false;
        };
        let cell = block.cell();
        let Some(state) = self.world.block(cell) else {
            return false;
        };
        let registry = self.world.registry();
        let local_eye =
            player.curr + Vec3::Y * Player::EYE_HEIGHT - cell.as_vec3();
        block.opened_by(registry, state)
            && registry.state(state).selection.iter().any(|b| {
                local_eye.distance_squared(local_eye.clamp(b.min, b.max))
                    <= crate::Target::REACH.powi(2)
            })
    }

    /// Throws `stack` from the player's eyes along their view; false when the throw has no
    /// room to leave, so the caller keeps the items.
    pub(super) fn throw(&mut self, stack: ItemStack) -> bool {
        let Ok((pos, look)) = self.players.single() else {
            return false;
        };
        let Ok(direction) = Dir3::new(look.direction()) else {
            return false;
        };
        let origin = pos.curr + Vec3::Y * (Player::EYE_HEIGHT - 0.2);
        let Some(item) =
            DroppedItem::thrown(stack, origin, direction, &self.world.view())
        else {
            // Trace only: a closed menu retries a blocked throw every frame.
            tracing::trace!(
                "no room to throw {} of item {}",
                stack.count,
                stack.item.id()
            );
            return false;
        };
        tracing::debug!("threw {} of item {}", stack.count, stack.item.id());
        item.spawn(&mut self.commands);
        true
    }

    /// Vanilla drop key over `slot`: throws one item or the whole stack, only with nothing
    /// carried, and takes them only once they are thrown. A crafting result throws whole
    /// batches; with the whole-stack modifier it keeps crafting and throwing while the result
    /// stays the same item.
    pub(super) fn throw_from(
        &mut self,
        menu: &mut ContainerMenu<'_>,
        slot: MenuSlot,
        amount: TransferAmount,
    ) {
        let Some(first) = menu.stack(slot).filter(|_| menu.carried().is_none())
        else {
            return;
        };
        while let Some(portion) = menu
            .portion(slot, amount)
            .filter(|portion| portion.item == first.item)
            && self.throw(portion)
        {
            menu.take(slot, amount);
            if amount == TransferAmount::One || !menu.is_result(slot) {
                return;
            }
        }
    }

    /// Vanilla click beyond the panel: throws all or one of the carried stack.
    pub(super) fn throw_carried(
        &mut self,
        menu: &mut ContainerMenu<'_>,
        amount: TransferAmount,
    ) {
        if let Some(held) = menu.carried()
            && self.throw(amount.portion(held))
        {
            menu.take_carried(amount);
        }
    }
}
