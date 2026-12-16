//! Per-player column interests, bounded parallel encoders and revisioned edits.
mod edits;
mod interest;
mod jobs;
mod landmarks;
use jobs::ColumnJob;

use crate::{
    ServerConfig,
    metrics::{Phase, ServerIo, ServerTickMetrics},
    sessions::ServerSessions,
};
use bevy::tasks::{Task, futures::check_ready};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use typed_builder::TypedBuilder;
use voxel_chunk::{ChunkPos, SkyScan};
use voxel_net::{ConnectionId, NetError, NetServer};
use voxel_protocol::*;
use voxel_world::{
    ChunkData, ChunkEdited, ChunkMap, ChunkPlanner, ChunkRevision,
    LandmarkWindow, Landmarks,
};

#[derive(TypedBuilder)]
pub(crate) struct ChunkReplicator {
    epoch: ChunkEpoch,
    radius: u8,
    // Horizon interest is session-local and independent of gameplay subscriptions.
    #[builder(default)]
    landmarks: landmarks::LandmarkInterest,
    #[builder(default)]
    last_center: Option<IVec2>,
    #[builder(default)]
    pending: VecDeque<IVec2>,
    #[builder(default)]
    installed: HashMap<IVec2, Box<[u64]>>,
    /// Ordered subscriptions outlive encoders and expire only on a successful unload.
    #[builder(default)]
    subscriptions: HashMap<IVec2, u64>,
    #[builder(default)]
    next_subscription: u64,
    /// Coalesce overflow repairs by live key, never losing an authoritative edit.
    #[builder(default)]
    repairs: HashSet<IVec2>,
    #[builder(default)]
    jobs: HashMap<IVec2, ColumnJob>,
    #[builder(default)]
    deltas: VecDeque<ChunkDelta>,
    #[builder(default = 4)]
    window: usize,
}

impl ChunkReplicator {
    /// Separate demand waiting for a slot, scheduled encodes and ready outbound messages.
    pub(crate) fn backlog(&self) -> (usize, usize, usize) {
        let mut active = 0;
        let mut ready = self.deltas.len();
        for job in self.jobs.values() {
            match job.ready_frames() {
                Some(count) => ready += count,
                None => active += 1,
            }
        }
        (
            self.pending.len().saturating_sub(self.jobs.len()),
            active,
            ready,
        )
    }

    /// Bootstrap area plus a bounded set of speculative requests.
    const PENDING_LIMIT: usize = 48;
    /// Limit concurrent compression and leave QUIC streams for actions and avatar data.
    const MAX_WINDOW: usize = 8;

    /// Starts an empty subscription and its independent flow-control window.
    pub fn new(epoch: ChunkEpoch, radius: u8) -> Self {
        Self::builder().epoch(epoch).radius(radius).build()
    }

    /// Fill available slots and drain completed jobs independently of slower neighboring columns.
    fn sync(
        &mut self,
        mut ctx: ChunkDelivery<'_, '_, '_>,
    ) -> Result<(), NetError> {
        self.recenter(&mut ctx)?;
        self.refill();
        self.send_edits(&mut ctx)?;
        // Welcome and removals use the same reliable order as landmark snapshots.
        self.landmarks.sync(self.epoch, &mut ctx)?;
        if self.pending.is_empty() {
            return Ok(());
        }
        let local = ctx.host.shares_columns(ctx.conn);
        let mut sent = 0;
        let mut index = 0;
        while index < self.pending.len() && sent < self.window {
            let Some(&key) = self.pending.get(index) else {
                break;
            };
            if !self.jobs.contains_key(&key) {
                if self.jobs.len() >= self.window {
                    index += 1;
                    continue;
                }
                // Count baseline demand only after admission; blocked opens are not new jobs.
                let Some((column, version)) = ctx.capture(key) else {
                    index += 1;
                    continue;
                };
                let revisions =
                    column.layers.iter().map(|(rev, _)| *rev).collect();
                let epoch = self.epoch;
                let subscription = self.open_column(&mut ctx, key)?;
                if local {
                    // No compression or byte buffers cross the integrated connection.
                    ctx.host.send_shared_column(ctx.conn, epoch, column)?;
                    ctx.metrics.request(version, true);
                    self.installed.insert(key, revisions);
                    self.pending.remove(index);
                    sent += 1;
                    continue;
                }
                ctx.metrics.request(version, false);
                // Keep the same-update fast path for jobs submitted after the collection pass.
                let mut job =
                    ColumnJob::start(epoch, subscription, column, revisions);
                job.collect(ctx.metrics)?;
                self.jobs.insert(key, job);
            }
            if let Some(job) = self.jobs.get_mut(&key) {
                match job.drain(&mut ctx) {
                    Ok(false) => {
                        index += 1;
                        continue;
                    },
                    Ok(true) => {},
                    Err(NetError::Full) => return Err(NetError::Full),
                    Err(error) => {
                        // Only backpressure can safely retry a partially sent baseline.
                        self.jobs.remove(&key);
                        return Err(error);
                    },
                }
            }
            if let Some(job) = self.jobs.remove(&key) {
                self.installed.insert(key, job.revisions);
            }
            self.pending.remove(index);
            sent += 1;
        }
        // Grow only after actually filling a window. Backpressure halves it in replicate.
        if sent == self.window {
            self.window = (self.window + 1).min(Self::MAX_WINDOW);
        }
        Ok(())
    }
}

type Loaded<'w, 's> =
    Query<'w, 's, (&'static ChunkData, &'static ChunkRevision)>;

#[derive(TypedBuilder)]
struct ChunkDelivery<'a, 'w, 's> {
    center: ChunkPos,
    margin: u8,
    host: &'a mut dyn NetServer,
    conn: ConnectionId,
    map: &'a ChunkMap,
    landmarks: &'a Landmarks,
    chunks: &'a Loaded<'w, 's>,
    // All consumers contribute to the same bounded set of column versions.
    metrics: &'a mut ServerTickMetrics,
}

impl ChunkDelivery<'_, '_, '_> {
    /// Look up only a requested vertical stack. Never scan the player's entire resident world.
    fn capture(&self, key: IVec2) -> Option<(ColumnData, u64)> {
        if !self.map.0.ready(key) {
            return None;
        }
        // A complete baseline includes the matching authoritative metadata.
        let biomes = self.map.0.biomes(key)?;
        // Revisions restart on reload, so fingerprint the layer lifetimes as well.
        // Do not include a peer's epoch or subscription in the shared version identity.
        let mut version = DefaultHasher::new();
        key.hash(&mut version);
        let mut layers = Vec::with_capacity(SkyScan::LAYERS);
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let pos = ChunkPos(IVec3::new(key.x, y, key.y));
            let entity = *self.map.0.get(&pos)?;
            let (data, revision) = self.chunks.get(entity).ok()?;
            (entity, revision.0).hash(&mut version);
            layers.push((revision.0, Arc::clone(&data.0)));
        }
        Some((
            ColumnData::builder()
                .key(key.to_array())
                .start(ChunkPos::MIN_Y)
                .layers(layers)
                .biomes(Some(Arc::clone(biomes)))
                .build(),
            version.finish(),
        ))
    }
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct ChunkSyncContext<'w, 's> {
    sessions: ResMut<'w, ServerSessions>,
    transport: ServerIo<'w>,
    metrics: ResMut<'w, ServerTickMetrics>,
    config: Res<'w, ServerConfig>,
    edits: MessageReader<'w, 's, ChunkEdited>,
    map: Res<'w, ChunkMap>,
    landmarks: Res<'w, Landmarks>,
    planner: ResMut<'w, ChunkPlanner>,
    chunks: Loaded<'w, 's>,
    players: Query<'w, 's, &'static crate::ServerPlayer>,
}

impl ChunkSyncContext<'_, '_> {
    /// Share committed edits across players, keeping demand and congestion per connection.
    pub fn replicate(mut ctx: ChunkSyncContext<'_, '_>) {
        // Reuse the planner clock from StreamingSet::Plan, after Collect has settled.
        ctx.metrics
            .record(Phase::Streaming, ctx.planner.streaming_elapsed());
        let started = std::time::Instant::now();
        let edits: Vec<_> = ctx.edits.read().collect();
        for (&conn, peer) in &mut ctx.sessions.peers {
            let Some(session) = &mut peer.session else {
                continue;
            };
            let chunks = &mut session.chunks;
            // Poll every admitted worker before controls, edits or a full first frame
            // can stop delivery. Removing a failed job leaves its key pending for recapture.
            chunks.jobs.retain(|key, job| {
                if let Err(error) = job.collect(&mut ctx.metrics) {
                    tracing::warn!(
                        "column {:?} encoding failed for connection {}: {}",
                        key,
                        conn.0,
                        error
                    );
                    return false;
                }
                true
            });
            for edit in &edits {
                chunks.edited(edit);
            }
            let Ok(player) = ctx.players.get(session.anchor) else {
                continue;
            };
            let center =
                ChunkPos::from_world(player.motion.position.floor().as_ivec3())
                    .0;
            if !peer.controls.is_empty()
                || (chunks.last_center == Some(center.0.xz())
                    // A stationary peer still sees edits made beyond its near radius.
                    && ctx.landmarks.settled(&chunks.landmarks.0, LandmarkWindow::peer(center.0.xz()))
                    && chunks.pending.is_empty()
                    && chunks.repairs.is_empty()
                    && chunks.deltas.is_empty())
            {
                continue;
            }
            let delivery = ChunkDelivery::builder()
                .center(center)
                .margin(ctx.config.unload_margin)
                .host(&mut ctx.transport)
                .metrics(&mut ctx.metrics)
                .conn(conn)
                .map(&ctx.map)
                .landmarks(&ctx.landmarks)
                .chunks(&ctx.chunks)
                .build();
            match chunks.sync(delivery) {
                Err(NetError::Full) => {
                    chunks.window = (chunks.window / 2).max(1)
                },
                Err(NetError::Disconnected) | Ok(()) => {},
                Err(err) => tracing::warn!(
                    "terrain replication failed for connection {}: {}",
                    conn.0,
                    err
                ),
            }
            // Pending jobs already have their full stack. Only genuinely missing
            // columns should compete for next tick's generation slots.
            ctx.planner.prioritize_columns(
                chunks
                    .pending
                    .iter()
                    .copied()
                    .filter(|key| !chunks.jobs.contains_key(key)),
            );
        }
        ctx.metrics.columns(started);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Demand cannot escape the negotiated radius, cross epochs or queue duplicate columns.
    #[test]
    fn validate_column_interest_before_work() {
        let center = ChunkPos(IVec3::ZERO);
        let mut peer = ChunkReplicator::new(ChunkEpoch(7), 4);
        peer.request_columns(ChunkEpoch(6), center, &[[1, 2]]);
        assert!(peer.pending.is_empty());
        peer.request_columns(
            ChunkEpoch(7),
            center,
            &[[4, 1], [4, 1], [3, 0], [6, 0], [i32::MIN, i32::MAX]],
        );
        assert_eq!(peer.pending, [IVec2::new(4, 1), IVec2::new(3, 0)]);
        let key = IVec2::new(1, 1);
        peer.installed
            .insert(key, vec![0; SkyScan::LAYERS].into_boxed_slice());
        peer.request_columns(ChunkEpoch(7), center, &[key.to_array()]);
        assert_eq!(peer.pending.len(), 2);
        peer.request(ChunkEpoch(7), ChunkPos(IVec3::new(1, 0, 1)));
        assert_eq!(peer.pending.front(), Some(&key));
    }

    /// Overflow repairs are unique across queue drains and repeated resync controls.
    #[test]
    fn saturated_repairs_share_the_admission_limit() {
        let epoch = ChunkEpoch(4);
        let mut peer = ChunkReplicator::new(epoch, 16);
        let key = IVec2::ZERO;
        peer.installed
            .insert(key, vec![0; SkyScan::LAYERS].into_boxed_slice());
        peer.pending.extend(
            (1..=ChunkReplicator::PENDING_LIMIT).map(|x| IVec2::X * x as i32),
        );
        peer.request(epoch, ChunkPos::default());
        assert_eq!(peer.repairs.len(), 1);
        peer.pending.pop_back();
        peer.request(epoch, ChunkPos::default());
        peer.pending.pop_back();
        peer.refill();
        assert_eq!(peer.pending.iter().filter(|&&k| k == key).count(), 1);
        assert!(peer.repairs.is_empty());
    }
}
