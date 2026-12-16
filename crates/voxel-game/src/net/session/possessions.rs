//! Reliable inventory and drop lifetimes, with loss-tolerant physical poses.
use bevy::prelude::*;
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_inventory::{Container, ItemStack, PLAYER_INVENTORY_SLOTS};
use voxel_player::{HotbarSelection, Inventory, LocalPlayer, Pickup};
use voxel_protocol::{
    ControlS2C, DropPose, NetEntityId, PickupLine, Tick, WireItemStack,
};
use voxel_scene::DropPlayback;
use voxel_world::DroppedItem;

struct InventoryFrame {
    hotbar: HotbarSelection,
    slots: Container<PLAYER_INVENTORY_SLOTS>,
    carried: Option<ItemStack>,
}

// The authoritative inventory and its receipts share the same readiness condition.
type LocalInventory = QueryState<
    (&'static mut Inventory, &'static mut HotbarSelection),
    With<LocalPlayer>,
>;

#[derive(TypedBuilder)]
#[builder(builder_method(vis = ""), builder_type(vis = ""))]
pub(super) struct Possessions {
    // No previous session's frames, queries or receipt watermarks can be supplied.
    #[builder(default, setter(skip))]
    pending: Option<InventoryFrame>,
    #[builder(default, setter(skip))]
    drops: HashMap<NetEntityId, (Entity, Tick)>,
    // Inventory baselines replace each other. Reliable events must survive that coalescing.
    #[builder(default, setter(skip))]
    pickups: PickupInbox,
    #[builder(default, setter(skip))]
    local: Option<LocalInventory>,
}

impl Default for Possessions {
    /// A connection creates its query lazily in the receiving world, never on the I/O thread.
    fn default() -> Self {
        Self::builder().build()
    }
}

/// The receipt clock is independent of lossy pose ticks and resets with the session.
#[derive(Default)]
struct PickupInbox {
    latest: Option<Tick>,
    pending: VecDeque<(Duration, Pickup)>,
    // Only validated receipts are published. Reuse at most one inventory of scratch space.
    validated: Vec<Pickup>,
}

impl PickupInbox {
    const LOADING_KEYS: usize = 16;
    const MAX_WAIT: Duration = Duration::from_secs(3);

    /// Validate the entire transaction against the negotiated item registry before publishing it.
    fn receive(
        &mut self,
        world: &World,
        tick: Tick,
        entries: Vec<PickupLine>,
        loading: bool,
    ) -> Result<(), String> {
        if self.latest.is_some_and(|last| tick.0 <= last.0) {
            return Ok(());
        }
        let mut slots = 0;
        self.validated.clear();
        for line in entries {
            // A receipt may exceed one stack. Validate its components on one real item.
            let stack = Possessions::resolve(
                world,
                WireItemStack {
                    item: line.item,
                    durability: line.durability,
                    count: 1,
                },
            )?;
            let limit = u32::from(stack.item.max_stack_size());
            if limit == 0
                || line.durability.is_some()
                    != stack.item.max_damage().is_some()
            {
                return Err(format!(
                    "invalid replicated stack for item {}",
                    line.item
                ));
            }
            slots += u32::from(line.count).div_ceil(limit);
            if slots > voxel_inventory::OFFHAND as u32 {
                return Err("invalid replicated stack count in pickup".into());
            }
            self.validated.push(Pickup::from((stack, line.count)));
        }
        let now = world.resource::<Time<Real>>().elapsed();
        self.expire(now);
        for mut pickup in self.validated.drain(..) {
            if loading {
                // Only the pre-spawn queue collapses keys across ticks. A live HUD
                // receives every line in order, even if several snapshots arrived together.
                if let Some(index) = self
                    .pending
                    .iter()
                    .position(|(_, old)| old.same_kind(&pickup))
                    && let Some((_, old)) = self.pending.remove(index)
                {
                    pickup.count += old.count;
                } else if self.pending.len() == Self::LOADING_KEYS {
                    self.pending.pop_front();
                }
            }
            self.pending.push_back((now, pickup));
        }
        self.latest = Some(tick);
        Ok(())
    }

    /// Drop stale loading hints even when a slow join receives no additional pickups.
    fn expire(&mut self, now: Duration) {
        while self
            .pending
            .front()
            .is_some_and(|(at, _)| now.saturating_sub(*at) > Self::MAX_WAIT)
        {
            self.pending.pop_front();
        }
    }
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
            ControlS2C::PickupReceipt {
                server_tick,
                entries,
            } => {
                // Repeated controls in one poll should not rebuild the archetype list.
                let players =
                    self.local.get_or_insert_with(|| world.query_filtered());
                let loading = players.query(world).is_empty();
                self.pickups.receive(world, server_tick, entries, loading)?;
            },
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
        // Never infer pickups from inventory differences, including on reconnect.
        if self.pending.is_none() && self.pickups.pending.is_empty() {
            return;
        }
        self.pickups
            .expire(world.resource::<Time<Real>>().elapsed());
        // QueryState incrementally discovers the local player's archetype on spawn.
        let players = self.local.get_or_insert_with(|| world.query_filtered());
        if let Ok((mut inventory, mut hotbar)) = players.single_mut(world) {
            if let Some(frame) = self.pending.take() {
                inventory.slots = frame.slots;
                inventory.carried = frame.carried;
                hotbar.set_if_neq(frame.hotbar);
            }
            if !self.pickups.pending.is_empty() {
                world.write_message_batch(
                    self.pickups.pending.drain(..).map(|(_, pickup)| pickup),
                );
            }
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
        // A cancelled join must not leak either queued or already emitted hints into the next world.
        self.pickups = PickupInbox::default();
        if let Some(mut messages) = world.get_resource_mut::<Messages<Pickup>>()
        {
            messages.clear();
        }
        for (_, (entity, _)) in self.drops.drain() {
            world.despawn(entity);
        }
    }
}
