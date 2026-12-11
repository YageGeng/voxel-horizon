//! Reliable inventory and drop lifetimes, with loss-tolerant physical poses.
use bevy::prelude::*;
use std::collections::HashMap;
use voxel_assets::Items;
use voxel_inventory::{Container, ItemStack, PLAYER_INVENTORY_SLOTS};
use voxel_player::{HotbarSelection, Inventory, LocalPlayer};
use voxel_protocol::{DropPose, NetEntityId, Tick, WireItemStack};
use voxel_world::DroppedItem;

struct InventoryFrame {
    hotbar: HotbarSelection,
    slots: Container<PLAYER_INVENTORY_SLOTS>,
    carried: Option<ItemStack>,
}

#[derive(Default)]
pub(super) struct Possessions {
    pending: Option<InventoryFrame>,
    drops: HashMap<NetEntityId, (Entity, Option<Tick>)>,
}

impl Possessions {
    /// Checks stack components against the same negotiated registry used by the server.
    pub(super) fn resolve(
        world: &World,
        wire: WireItemStack,
    ) -> Result<ItemStack, String> {
        world
            .resource::<Items>()
            .0
            .by_id(wire.item)
            .and_then(|item| wire.resolve(item))
            .ok_or_else(|| {
                format!("invalid replicated stack for item {}", wire.item)
            })
    }

    /// Retains a complete baseline until the local player exists after world entry.
    pub(super) fn inventory(
        &mut self,
        world: &World,
        hotbar: u8,
        slots: Vec<(u8, WireItemStack)>,
        carried: Option<WireItemStack>,
    ) -> Result<(), String> {
        let hotbar = HotbarSelection::new(hotbar.into())
            .ok_or("invalid hotbar selection")?;
        let slots = slots
            .into_iter()
            .map(|(slot, stack)| {
                Ok((usize::from(slot), Self::resolve(world, stack)?))
            })
            .collect::<Result<_, String>>()?;
        self.pending = Some(InventoryFrame {
            hotbar,
            slots,
            carried: carried.map(|s| Self::resolve(world, s)).transpose()?,
        });
        Ok(())
    }

    /// Replaces all storage cells together so slots absent from a newer baseline clear.
    pub(super) fn apply_inventory(&mut self, world: &mut World) {
        let Some(frame) = self.pending.as_ref() else {
            return;
        };
        let mut players = world.query_filtered::<(&mut Inventory, &mut HotbarSelection), With<LocalPlayer>>();
        if let Ok((mut inventory, mut hotbar)) = players.single_mut(world) {
            inventory.slots = frame.slots.clone();
            inventory.carried = frame.carried;
            hotbar.set_if_neq(frame.hotbar);
            self.pending = None;
        }
    }

    /// Installs the ground entity at its authoritative center for the normal scene renderer.
    pub(super) fn spawn(
        &mut self,
        world: &mut World,
        id: NetEntityId,
        stack: WireItemStack,
        position: [f32; 3],
        velocity: [f32; 3],
    ) -> Result<(), String> {
        let drop = DroppedItem::mirrored(
            Self::resolve(world, stack)?,
            position.into(),
            velocity.into(),
        )
        .ok_or("invalid drop pose")?;
        self.remove(world, id);
        let entity = world
            .spawn((drop, Transform::from_translation(position.into())))
            .id();
        self.drops.insert(id, (entity, None));
        Ok(())
    }

    /// Replaces a merged or partially collected stack while preserving its latest pose.
    pub(super) fn update(
        &mut self,
        world: &mut World,
        id: NetEntityId,
        stack: WireItemStack,
    ) -> Result<(), String> {
        let stack = Self::resolve(world, stack)?;
        if let Some(&(entity, _)) = self.drops.get(&id)
            && let Some(drop) = world.get::<DroppedItem>(entity)
            && let Some(next) =
                DroppedItem::mirrored(stack, drop.position(), drop.velocity())
        {
            world.entity_mut(entity).insert(next);
        }
        Ok(())
    }

    /// Tracks the newest tick per drop because one snapshot may span multiple datagrams.
    pub(super) fn poses(
        &mut self,
        world: &mut World,
        tick: Tick,
        poses: Vec<DropPose>,
    ) {
        for pose in poses {
            if let Some((entity, last)) = self.drops.get_mut(&pose.id)
                && last.is_none_or(|t| tick.0 >= t.0)
                && let Some(drop) = world.get::<DroppedItem>(*entity)
                && let Some(next) = DroppedItem::mirrored(
                    drop.stack(),
                    pose.position.into(),
                    pose.velocity.into(),
                )
            {
                // Replacement refreshes the drop index. Keep rotation and scale owned by the renderer.
                world.entity_mut(*entity).insert(next);
                if let Some(mut transform) = world.get_mut::<Transform>(*entity)
                {
                    transform.translation = pose.position.into();
                }
                *last = Some(tick);
            }
        }
    }

    /// Retires the visual when its reliable lifetime or subscription ends.
    pub(super) fn remove(&mut self, world: &mut World, id: NetEntityId) {
        if let Some((entity, _)) = self.drops.remove(&id) {
            world.despawn(entity);
        }
    }

    /// Releases every mirrored stack when disconnecting before individual despawns arrive.
    pub(super) fn clear(&mut self, world: &mut World) {
        for (_, (entity, _)) in self.drops.drain() {
            world.despawn(entity);
        }
    }
}
