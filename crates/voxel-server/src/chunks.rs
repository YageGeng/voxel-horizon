//! Per-connection terrain baselines, hysteresis and revision tracking.

use crate::{ServerConfig, ServerTransport, sessions::ServerSessions};
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};
use typed_builder::TypedBuilder;
use voxel_chunk::ChunkPos;
use voxel_net::{ConnectionId, NetError, NetServer};
use voxel_protocol::*;
use voxel_world::{ChunkCoord, ChunkData, ChunkEdited, ChunkRevision};

/// CPU compression runs off the simulation thread; completed bytes survive backpressure.
pub(crate) enum Baseline {
    Encoding(Task<Result<ChunkSnapshot, ProtocolError>>),
    Ready(ChunkSnapshot),
}

#[derive(TypedBuilder)]
pub(crate) struct ChunkReplicator {
    #[builder(default)]
    last_center: Option<ChunkPos>,
    #[builder(default)]
    dirty: bool,
    epoch: ChunkEpoch,
    radius: u8,
    #[builder(default)]
    jobs: HashMap<ChunkPos, (ChunkRevision, Baseline)>,
    #[builder(default)]
    installed: HashMap<ChunkPos, ChunkRevision>,
    #[builder(default)]
    requested: HashSet<ChunkPos>,
    #[builder(default)]
    deltas: VecDeque<(ChunkPos, ChunkDelta)>,
}

impl ChunkReplicator {
    /// Maximum queued edits before revision repair falls back to baselines.
    const DELTA_LIMIT: usize = 128;
    /// Maximum evictions carried by one control frame.
    const UNLOAD_LIMIT: usize = 256;
    /// Maximum independent transfers submitted per peer per tick.
    const TRANSFER_BUDGET: usize = 8;

    /// Remembers movement and world changes even while reliable controls are blocked.
    fn needs_sync(&mut self, center: ChunkPos, changed: bool) -> bool {
        self.dirty |=
            self.last_center.replace(center) != Some(center) || changed;
        self.dirty
            || !self.jobs.is_empty()
            || !self.requested.is_empty()
            || !self.deltas.is_empty()
    }

    /// Starts an empty baseline set for a newly authenticated connection.
    pub fn new(epoch: ChunkEpoch, radius: u8) -> Self {
        Self::builder().epoch(epoch).radius(radius).build()
    }

    /// Invalidates only this peer's baseline; normal interest checks govern its replacement.
    pub fn request(&mut self, epoch: ChunkEpoch, pos: ChunkPos) {
        if self.epoch == epoch && self.installed.remove(&pos).is_some() {
            // Retain interest even in a previously installed hysteresis-margin chunk.
            self.requested.insert(pos);
            self.dirty = true;
        }
    }

    /// Includes the neighbor columns sampled at the edge of the client's mesh radius.
    fn data_radius_sq(&self, margin: u8) -> u64 {
        // Twice the radius represents the same 1.5-chunk halo as the terrain planner.
        (2 * (u64::from(self.radius) + u64::from(margin)) + 3).pow(2) / 4
    }

    /// Uses the same horizontal interest boundary for terrain and dropped items.
    pub(crate) fn sees_drop(&self, center: ChunkPos, position: Vec3) -> bool {
        Self::horizontal_sq(
            ChunkPos::from_world(position.floor().as_ivec3()).0,
            center,
        ) <= self.data_radius_sq(0)
    }

    /// Measures horizontal column distance without overflowing across world edges.
    fn horizontal_sq(pos: ChunkPos, center: ChunkPos) -> u64 {
        u64::from(pos.0.x.abs_diff(center.0.x)).pow(2)
            + u64::from(pos.0.z.abs_diff(center.0.z)).pow(2)
    }

    /// Sends a bounded batch of evictions and retains baselines until control accepts them.
    fn unload(
        &mut self,
        center: ChunkPos,
        margin: u8,
        host: &mut dyn NetServer,
        conn: ConnectionId,
    ) -> Result<(), NetError> {
        let keep = self.data_radius_sq(margin);
        let expired: Vec<_> = self
            .installed
            .keys()
            .chain(&self.requested)
            .filter(|&&pos| Self::horizontal_sq(pos, center) > keep)
            .take(Self::UNLOAD_LIMIT)
            .copied()
            .collect();
        if !expired.is_empty() {
            host.send_control(
                conn,
                ControlS2C::UnloadChunks {
                    epoch: self.epoch,
                    coords: expired
                        .iter()
                        .map(|pos| pos.0.to_array())
                        .collect(),
                },
            )?;
            self.dirty |= expired.len() == Self::UNLOAD_LIMIT;
            for pos in expired {
                self.installed.remove(&pos);
                self.requested.remove(&pos);
            }
        }
        Ok(())
    }

    /// Advances contiguous edits first, then repairs missing baselines in feet-column order.
    fn sync(&mut self, ctx: ChunkDelivery<'_, '_, '_>) -> Result<(), NetError> {
        let ChunkDelivery {
            center,
            margin,
            host,
            conn,
            edits,
            chunks,
        } = ctx;
        let keep = self.data_radius_sq(margin);
        // A full bulk stream can outlive the ChunkEdited message. Keep a bounded retry
        // queue; a revision gap beyond this window is repaired by a fresh baseline.
        for edit in edits {
            if self.deltas.len() == Self::DELTA_LIMIT {
                break;
            }
            if Self::horizontal_sq(edit.pos, center) <= keep
                && self.installed.contains_key(&edit.pos)
                && let Some(base) = edit.rev.0.checked_sub(1)
            {
                let delta = ChunkDelta::builder()
                    .epoch(self.epoch)
                    .pos(edit.pos.0.to_array())
                    .base_rev(base)
                    .new_rev(edit.rev.0)
                    .edits(
                        edit.edits
                            .iter()
                            .map(|(pos, id)| (pos.index() as u16, id.0))
                            .collect(),
                    )
                    .build();
                self.deltas.push_back((edit.pos, delta));
            }
        }
        self.unload(center, margin, host, conn)?;
        let mut budget = Self::TRANSFER_BUDGET;
        while let Some((pos, delta)) = self.deltas.pop_front() {
            if let Some(base) = self.installed.get_mut(&pos)
                && base.0 == delta.base_rev
                && Self::horizontal_sq(pos, center) <= keep
            {
                let revision = ChunkRevision(delta.new_rev);
                let message = StreamS2C::ChunkDelta(delta);
                if let Err(error) = host.send_stream_ref(conn, &message) {
                    if matches!(error, NetError::Full)
                        && let StreamS2C::ChunkDelta(delta) = message
                    {
                        self.deltas.push_front((pos, delta));
                    }
                    return Err(error);
                }
                *base = revision;
                budget -= 1;
            }
            if budget == 0 {
                self.dirty = true;
                return Ok(());
            }
        }
        let mut pending = Vec::new();
        for (coord, data, rev) in chunks {
            let horizontal = Self::horizontal_sq(coord.0, center);
            // Retained margin chunks also need revision repair after a full transport queue.
            if horizontal > keep
                || self.installed.get(&coord.0) == Some(rev)
                || (horizontal > self.data_radius_sq(0)
                    && !self.installed.contains_key(&coord.0)
                    && !self.requested.contains(&coord.0))
            {
                continue;
            }
            pending.push((
                (
                    !self.requested.contains(&coord.0),
                    horizontal != 0,
                    center.distance_sq(coord.0),
                    coord.0.0.to_array(),
                ),
                coord.0,
                data,
                *rev,
            ));
        }
        // Keep only the nearest bounded batch. Dropping obsolete jobs cancels teleported work.
        if pending.len() > budget {
            self.dirty = true;
            pending.select_nth_unstable_by_key(budget, |entry| entry.0);
            pending.truncate(budget);
        }
        pending.sort_unstable_by_key(|entry| entry.0);
        self.jobs.retain(|pos, (rev, _)| {
            pending.iter().any(|(_, candidate, _, current)| {
                candidate == pos && current == rev
            })
        });
        let mut waiting_for_nearer = false;
        for (_, pos, data, rev) in pending {
            let epoch = self.epoch;
            let (_, baseline) = self.jobs.entry(pos).or_insert_with(|| {
                let data = Arc::clone(&data.0);
                let task = AsyncComputeTaskPool::get().spawn(async move {
                    ChunkSnapshot::encode(epoch, pos.0.to_array(), rev.0, &data)
                });
                (rev, Baseline::Encoding(task))
            });
            if let Baseline::Encoding(task) = baseline {
                let Some(result) = check_ready(task) else {
                    // Start lower-priority encoders concurrently, preserving submission order.
                    waiting_for_nearer = true;
                    continue;
                };
                match result {
                    Ok(snapshot) => *baseline = Baseline::Ready(snapshot),
                    Err(error) => {
                        self.jobs.remove(&pos);
                        return Err(error.into());
                    },
                }
            }
            if !waiting_for_nearer
                && let Some((_, Baseline::Ready(snapshot))) =
                    self.jobs.remove(&pos)
            {
                let message = StreamS2C::ChunkSnapshot(snapshot);
                if let Err(error) = host.send_stream_ref(conn, &message) {
                    if matches!(error, NetError::Full)
                        && let StreamS2C::ChunkSnapshot(snapshot) = message
                    {
                        self.jobs.insert(pos, (rev, Baseline::Ready(snapshot)));
                    }
                    return Err(error);
                }
                self.installed.insert(pos, rev);
                self.requested.remove(&pos);
            }
        }
        Ok(())
    }
}

type TerrainChanges = Or<(Added<ChunkData>, Changed<ChunkRevision>)>;

type Loaded<'w, 's> = Query<
    'w,
    's,
    (
        &'static ChunkCoord,
        &'static ChunkData,
        &'static ChunkRevision,
    ),
>;

#[derive(TypedBuilder)]
struct ChunkDelivery<'a, 'w, 's> {
    center: ChunkPos,
    margin: u8,
    host: &'a mut dyn NetServer,
    conn: ConnectionId,
    edits: &'a [&'a ChunkEdited],
    chunks: &'a Loaded<'w, 's>,
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct ChunkSyncContext<'w, 's> {
    sessions: ResMut<'w, ServerSessions>,
    transport: ResMut<'w, ServerTransport>,
    config: Res<'w, ServerConfig>,
    edits: MessageReader<'w, 's, ChunkEdited>,
    changed: Query<'w, 's, (), TerrainChanges>,
    chunks: Loaded<'w, 's>,
    players: Query<'w, 's, &'static crate::ServerPlayer>,
}

impl ChunkSyncContext<'_, '_> {
    /// Shares this tick's committed edits while maintaining independent transport budgets.
    pub fn replicate(mut ctx: ChunkSyncContext<'_, '_>) {
        let edits: Vec<_> = ctx.edits.read().collect();
        let changed = !ctx.changed.is_empty();
        for (&conn, peer) in &mut ctx.sessions.peers {
            if let Some(session) = &mut peer.session {
                // Follow the same feet position used for collision and movement snapshots.
                let Ok(player) = ctx.players.get(session.anchor) else {
                    continue;
                };
                let center = ChunkPos::from_world(
                    player.motion.position.floor().as_ivec3(),
                )
                .0;
                if !session.chunks.needs_sync(center, changed)
                    || !peer.controls.is_empty()
                {
                    continue;
                }
                session.chunks.dirty = false;
                let delivery = ChunkDelivery::builder()
                    .center(center)
                    .margin(ctx.config.unload_margin)
                    .host(ctx.transport.host())
                    .conn(conn)
                    .edits(&edits)
                    .chunks(&ctx.chunks)
                    .build();
                if let Err(err) = session.chunks.sync(delivery) {
                    session.chunks.dirty = true;
                    if matches!(err, NetError::Full | NetError::Disconnected) {
                        continue;
                    }
                    tracing::warn!(
                        "terrain replication failed for connection {}: {}",
                        conn.0,
                        err
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A settled subscription sleeps until movement, terrain changes or retry work invalidate it.
    #[test]
    fn settled_peers_skip_replication() {
        let center = ChunkPos(IVec3::ZERO);
        let mut peer = ChunkReplicator::new(ChunkEpoch(7), 1);
        assert!(peer.needs_sync(center, false));
        peer.dirty = false;
        assert!(!peer.needs_sync(center, false));
        assert!(peer.needs_sync(center, true));
        assert!(peer.needs_sync(center, false));
        peer.dirty = false;
        peer.installed.insert(center, ChunkRevision(1));
        peer.request(ChunkEpoch(7), center);
        assert!(peer.needs_sync(center, false));
        peer.requested.clear();
        peer.dirty = false;
        assert!(peer.needs_sync(ChunkPos(IVec3::X), false));
    }
}
