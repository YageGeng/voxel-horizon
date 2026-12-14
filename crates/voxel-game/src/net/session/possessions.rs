//! Reliable inventory and drop lifetimes, with loss-tolerant physical poses.
use bevy::prelude::*;
use std::collections::HashMap;
use voxel_assets::Items;
use voxel_inventory::{Container, ItemStack, PLAYER_INVENTORY_SLOTS};
use voxel_player::{HotbarSelection, Inventory, LocalPlayer};
use voxel_protocol::{ControlS2C, DropPose, NetEntityId, Tick, WireItemStack};
use voxel_scene::DropPlayback;
use voxel_world::DroppedItem;

struct InventoryFrame {
    hotbar: HotbarSelection,
    slots: Container<PLAYER_INVENTORY_SLOTS>,
    carried: Option<ItemStack>,
}

#[derive(Default)]
pub(super) struct Possessions {
    pending: Option<InventoryFrame>,
    drops: HashMap<NetEntityId, (Entity, Tick)>,
}

impl Possessions {
    /// Apply reliable stack and drop ownership changes after admission.
    pub(super) fn control(
        &mut self,
        world: &mut World,
        control: ControlS2C,
    ) -> Result<(), String> {
        match control {
            ControlS2C::InventorySync {
                hotbar,
                slots,
                carried,
            } => self.inventory(world, hotbar, slots, carried)?,
            ControlS2C::DropSpawned {
                server_tick,
                id,
                stack,
                position,
                velocity,
            } => self.spawn(
                world,
                server_tick,
                stack,
                DropPose::builder()
                    .id(id)
                    .position(position)
                    .velocity(velocity)
                    .build(),
            )?,
            ControlS2C::DropUpdated { id, stack } => {
                self.update(world, id, stack)?
            },
            ControlS2C::DropDespawned { id } => self.remove(world, id),
            _ => {},
        }
        Ok(())
    }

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
    fn inventory(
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
    fn spawn(
        &mut self,
        world: &mut World,
        tick: Tick,
        stack: WireItemStack,
        pose: DropPose,
    ) -> Result<(), String> {
        let id = pose.id;
        let position = Vec3::from(pose.position);
        let drop = DroppedItem::mirrored(
            Self::resolve(world, stack)?,
            position,
            pose.velocity.into(),
        )
        .ok_or("invalid drop pose")?;
        self.remove(world, id);
        // A separate render timeline survives replacements of the authoritative stack.
        let playback = DropPlayback::new(
            world.resource::<Time<Real>>().elapsed_secs_f64(),
            &drop,
        );
        let entity = world
            .spawn((drop, playback, Transform::from_translation(position)))
            .id();
        // Anchor even the first datagram to server simulation time.
        self.drops.insert(id, (entity, tick));
        Ok(())
    }

    /// Replaces a merged or partially collected stack while preserving its latest pose.
    fn update(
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
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        for pose in poses {
            if let Some((entity, last)) = self.drops.get_mut(&pose.id)
                && tick.0 > last.0
                && let Some(drop) = world.get::<DroppedItem>(*entity)
                && let Some(next) = DroppedItem::mirrored(
                    drop.stack(),
                    pose.position.into(),
                    pose.velocity.into(),
                )
            {
                // Resting poses are periodically rebroadcast for loss recovery. Keep
                // the ordering watermark but avoid waking the index or restarting the bob.
                let previous = std::mem::replace(last, tick);
                if drop.at_rest()
                    && next.at_rest()
                    && drop.position() == next.position()
                {
                    continue;
                }
                // Replacing the physical component updates the spatial index immediately.
                // Only the animation system writes the visible transform between packets.
                let mut replica = world.entity_mut(*entity);
                if let Some(mut playback) = replica.get_mut::<DropPlayback>() {
                    let interval = (tick.0 - previous.0) as f64
                        / f64::from(voxel_physics::PLAYER_FIXED_HZ);
                    playback.push(now, interval, &next);
                }
                replica.insert(next);
            }
        }
    }

    /// Retires the visual when its reliable lifetime or subscription ends.
    fn remove(&mut self, world: &mut World, id: NetEntityId) {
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
