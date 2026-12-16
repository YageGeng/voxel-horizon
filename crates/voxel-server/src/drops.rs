//! Authoritative ground-item identity, pickup arbitration and interest replication.

use crate::{ServerPlayer, metrics::ServerIo, sessions::ServerSessions};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::collections::{HashMap, HashSet};
use typed_builder::TypedBuilder;
use voxel_chunk::ChunkPos;
use voxel_inventory::PLAYER_INVENTORY_SLOTS;
use voxel_net::{ConnectionId, EncodedDatagram, NetError, NetServer};
use voxel_protocol::{
    ControlS2C, DatagramS2C, DropPose, MAX_DATAGRAM_BYTES, NetEntityId,
    PickupLine, Tick, WireItemStack,
};
use voxel_world::DroppedItem;

/// Stable identity retained while a ground stack moves between terrain chunks.
#[derive(Component)]
pub struct ReplicatedDrop(pub NetEntityId);

#[derive(Resource, Default)]
pub(crate) struct NextNetEntityId(u64);

impl NextNetEntityId {
    /// Allocate one nonzero lifetime across both drops and wildlife without wrapping.
    pub(crate) fn allocate(&mut self) -> Option<NetEntityId> {
        let Some(id) = self.0.checked_add(1) else {
            tracing::error!("network entity IDs exhausted");
            return None;
        };
        self.0 = id;
        Some(NetEntityId(id))
    }

    /// Restores the parked identity or assigns a fresh one when a stack first enters the world.
    pub(crate) fn assign(
        event: On<'_, '_, Add<DroppedItem>>,
        mut commands: Commands<'_, '_>,
        mut drops: Query<'_, '_, &mut DroppedItem>,
        mut next: ResMut<'_, Self>,
    ) {
        if let Ok(mut drop) = drops.get_mut(event.entity) {
            let id = if let Some(id) = drop.replication_id {
                id
            } else {
                // Fresh stacks and wildlife share the same monotonic ID space.
                let Some(id) = next.allocate() else { return };
                drop.replication_id = Some(id.0);
                id.0
            };
            commands
                .entity(event.entity)
                .insert(ReplicatedDrop(NetEntityId(id)));
        }
    }
}

/// Reuse the recipient table across ticks, moving only completed lines into the FIFO.
#[derive(Default)]
pub(crate) struct PickupBatch(HashMap<(ConnectionId, Entity), Vec<PickupLine>>);

impl PickupBatch {
    /// Preserve first encounter order and the same component identity as stack merging.
    fn record(
        &mut self,
        recipient: (ConnectionId, Entity),
        stack: WireItemStack,
        moved: u8,
    ) {
        let entries = self.0.entry(recipient).or_default();
        if let Some(line) = entries.iter_mut().find(|line| {
            (line.item, line.durability) == (stack.item, stack.durability)
        }) {
            // Nothing removes items during arbitration, so even all 36 slots fit in u16.
            line.count = line
                .count
                .checked_add(u16::from(moved))
                .expect("pickup exceeds storage");
        } else {
            entries.push(PickupLine {
                item: stack.item,
                durability: stack.durability,
                count: u16::from(moved),
            });
        }
    }
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct DropPickup<'w, 's> {
    sessions: ResMut<'w, ServerSessions>,
    players: Query<'w, 's, &'static mut ServerPlayer>,
    drops: Query<'w, 's, (Entity, &'static mut DroppedItem)>,
    commands: Commands<'w, 's>,
}

impl DropPickup<'_, '_> {
    /// Maximum distance from the player body at which a stack can be collected.
    const PICKUP_RADIUS: f32 = 1.4;

    /// Resolves each ready stack exactly once against connected players in stable priority order.
    pub(crate) fn resolve(
        mut ctx: DropPickup<'_, '_>,
        mut peers: Local<'_, Vec<(ConnectionId, Entity)>>,
        mut collected: Local<'_, PickupBatch>,
    ) {
        if ctx.drops.is_empty() {
            return;
        }
        // Keep the arbitration buffers at their high-water capacities between ticks.
        peers.clear();
        peers.extend(ctx.sessions.peers.iter().filter_map(|(&conn, peer)| {
            Some((conn, peer.session.as_ref()?.anchor))
        }));
        peers.sort_unstable_by_key(|(conn, _)| conn.0);
        for (entity, mut drop) in &mut ctx.drops {
            if !drop.ready() {
                continue;
            }
            for &(conn, anchor) in peers.iter() {
                let Ok(mut player) = ctx.players.get_mut(anchor) else {
                    continue;
                };
                let body = player.motion.body();
                let center = drop.position();
                let stack = drop.stack();
                // Skip full contenders before collect_within starts its retry cooldown.
                if center.distance_squared(center.clamp(body.min, body.max))
                    > Self::PICKUP_RADIUS * Self::PICKUP_RADIUS
                    || !player
                        .inventory
                        .as_ref()
                        .iter()
                        .take(PLAYER_INVENTORY_SLOTS - 1)
                        .any(|slot| {
                            slot.is_none_or(|s| {
                                s.stacks_with(stack) && !s.is_full()
                            })
                        })
                {
                    continue;
                }
                // Only this transfer knows how many items fit, even for a partial pickup.
                let moved = drop.collect_within(
                    &mut player.inventory,
                    0..PLAYER_INVENTORY_SLOTS - 1,
                );
                if moved > 0 {
                    collected.record((conn, anchor), stack.into(), moved);
                    if drop.stack().count == 0 {
                        ctx.commands.entity(entity).despawn();
                    }
                    break;
                }
            }
        }
        // Bind both reliable frames to the original session, never to observers of the drop.
        let server_tick = Tick(ctx.sessions.tick);
        for ((conn, anchor), entries) in collected.0.drain() {
            if let Some(peer) = ctx.sessions.peers.get_mut(&conn)
                && peer.session.as_ref().is_some_and(|s| s.anchor == anchor)
                && let Ok(player) = ctx.players.get(anchor)
            {
                peer.controls.push_back(player.inventory_sync());
                peer.controls.push_back(ControlS2C::PickupReceipt {
                    server_tick,
                    entries,
                });
            }
        }
    }
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct DropReplication<'w, 's> {
    sessions: ResMut<'w, ServerSessions>,
    // Meter each recipient while keeping a single shared encoded datagram.
    transport: ServerIo<'w>,
    players: Query<'w, 's, &'static ServerPlayer>,
    drops: Query<'w, 's, (&'static ReplicatedDrop, &'static DroppedItem)>,
}

impl DropReplication<'_, '_> {
    // Reserve reliable capacity for inventory changes even when a dense column enters view.
    pub(crate) const CONTROL_BACKLOG: usize = 128;

    /// Queues ordered lifecycle changes independently of the lossy pose channel.
    pub(crate) fn reconcile(
        mut ctx: DropReplication<'_, '_>,
        mut visible: Local<'_, HashSet<NetEntityId>>,
    ) {
        // The last despawn still needs delivery after the world becomes empty.
        if ctx.drops.is_empty()
            && ctx.sessions.peers.values().all(|peer| {
                peer.session
                    .as_ref()
                    .is_none_or(|s| s.known_drops.is_empty())
            })
        {
            return;
        }
        // Baselines and pose updates must share the same clock even when delivery is delayed.
        let server_tick = Tick(ctx.sessions.tick);
        for peer in ctx.sessions.peers.values_mut() {
            let Some(session) = &mut peer.session else {
                continue;
            };
            let Ok(player) = ctx.players.get(session.anchor) else {
                continue;
            };
            let center =
                ChunkPos::from_world(player.motion.position.floor().as_ivec3())
                    .0;
            visible.clear();
            for (id, drop) in &ctx.drops {
                if !session.chunks.sees_drop(center, drop.position()) {
                    continue;
                }
                visible.insert(id.0);
                if peer.controls.len() >= Self::CONTROL_BACKLOG {
                    continue;
                }
                let stack = drop.stack();
                match session.known_drops.insert(id.0, stack) {
                    None => peer.controls.push_back(ControlS2C::DropSpawned {
                        server_tick,
                        id: id.0,
                        stack: stack.into(),
                        position: drop.position().to_array(),
                        velocity: drop.velocity().to_array(),
                    }),
                    Some(old) if old != stack => {
                        peer.controls.push_back(ControlS2C::DropUpdated {
                            id: id.0,
                            stack: stack.into(),
                        })
                    },
                    _ => {},
                }
            }
            session.known_drops.retain(|id, _| {
                if visible.contains(id)
                    || peer.controls.len() >= Self::CONTROL_BACKLOG
                {
                    true
                } else {
                    peer.controls
                        .push_back(ControlS2C::DropDespawned { id: *id });
                    false
                }
            });
        }
    }

    /// Shares encoded frames among identical audiences. Resting poses repeat for loss recovery.
    pub(crate) fn broadcast(
        mut ctx: DropReplication<'_, '_>,
        mut last_rest: Local<'_, HashSet<NetEntityId>>,
        mut cadence: Local<'_, u32>,
        mut resting: Local<'_, HashSet<NetEntityId>>,
        mut ready: Local<'_, Vec<ConnectionId>>,
        mut poses: Local<'_, Vec<(u64, DropPose)>>,
    ) {
        if ctx.drops.is_empty() {
            last_rest.clear();
            return;
        }
        *cadence = (*cadence + 1) % voxel_core::DayTime::TPS;
        resting.clear();
        ready.clear();
        ready.extend(ctx.sessions.peers.iter().filter_map(|(&conn, peer)| {
            (peer.controls.is_empty() && peer.session.is_some()).then_some(conn)
        }));
        ready.sort_unstable_by_key(|conn| conn.0);
        let tick = Tick(ctx.sessions.tick);
        // Each batch has its own mask namespace, so larger servers never truncate an audience.
        for batch in ready.chunks(u64::BITS as usize) {
            poses.clear();
            for (id, drop) in &ctx.drops {
                if drop.at_rest() {
                    resting.insert(id.0);
                    if last_rest.contains(&id.0) && *cadence != 0 {
                        continue;
                    }
                }
                let mut mask = 0u64;
                for (bit, conn) in batch.iter().enumerate() {
                    if ctx
                        .sessions
                        .peers
                        .get(conn)
                        .and_then(|peer| peer.session.as_ref())
                        .is_some_and(|s| s.known_drops.contains_key(&id.0))
                    {
                        mask |= 1 << bit;
                    }
                }
                if mask != 0 {
                    poses.push((
                        mask,
                        DropPose::builder()
                            .id(id.0)
                            .position(drop.position().to_array())
                            .velocity(drop.velocity().to_array())
                            .build(),
                    ));
                }
            }
            // Group in a reusable flat buffer without allocating keys or lists per drop.
            poses.sort_unstable_by_key(|(mask, _)| *mask);
            for group in poses.chunk_by(|a, b| a.0 == b.0) {
                if let Err(error) =
                    Self::send(&mut ctx.transport, tick, batch, group)
                {
                    tracing::warn!(
                        "could not publish ground item poses: {}",
                        error
                    );
                }
            }
        }
        std::mem::swap(&mut *last_rest, &mut *resting);
    }

    /// Splits an audience's poses at exact framed datagram boundaries before encoding once.
    fn send(
        host: &mut dyn NetServer,
        tick: Tick,
        viewers: &[ConnectionId],
        poses: &[(u64, DropPose)],
    ) -> Result<(), NetError> {
        let header = DatagramS2C::drops_header_size(tick)?;
        let Some(&(mask, _)) = poses.first() else {
            return Ok(());
        };
        let mut pending = poses.iter().map(|(_, pose)| *pose).peekable();
        while pending.peek().is_some() {
            let mut frame = Vec::new();
            let mut bytes = 0;
            while let Some(pose) = pending.peek() {
                let size = pose.wire_size()?;
                if DatagramS2C::snapshot_frame_size(
                    header,
                    frame.len() + 1,
                    bytes + size,
                )? > MAX_DATAGRAM_BYTES
                {
                    break;
                }
                bytes += size;
                frame.extend(pending.next());
            }
            if frame.is_empty() {
                return Err(voxel_protocol::ProtocolError::FrameTooLarge.into());
            }
            let packet =
                EncodedDatagram::encode(&DatagramS2C::DropsSnapshot {
                    server_tick: tick,
                    drops: frame,
                })?;
            for (bit, &conn) in viewers.iter().enumerate() {
                if mask & (1 << bit) == 0 {
                    continue;
                }
                match host.send_encoded_datagram(conn, &packet) {
                    Ok(()) | Err(NetError::Full | NetError::Disconnected) => {},
                    Err(error) => tracing::warn!(
                        "drop datagram to connection {} failed: {}",
                        conn.0,
                        error
                    ),
                }
            }
        }
        Ok(())
    }
}
