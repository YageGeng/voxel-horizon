//! Revision-aware background decoding for the replicated terrain mirror.

use super::NetSession;
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_player::{ExploredMap, LocalPlayer, Look, MapProjection, PhysicsPos};
use voxel_protocol::*;
use voxel_world::{
    ChunkMap, ChunkPlanner, ChunkRevision, RemoteChunks, RemoteSpawn,
};

type Decoding = Task<Result<ColumnData, ProtocolError>>;

mod demand;
mod subscriptions;

use demand::ColumnRequests;
use subscriptions::Subscriptions;

#[derive(Default, TypedBuilder)]
pub(super) struct TerrainInbox {
    pub(super) requests: ColumnRequests,
    subscriptions: Subscriptions,
    decoding: Vec<(IVec2, Decoding)>,
    ready: VecDeque<ColumnData>,
    retiring: HashSet<IVec2>,
    pending:
        HashMap<ChunkPos, (ChunkRevision, Task<Result<Chunk, ProtocolError>>)>,
    // A shared column waits in the same installation queue as decoded QUIC fragments.
    // Order its overtaking edits by base revision, not packet or worker completion order.
    deferred: BTreeMap<(ChunkPos, u64), ChunkDelta>,
    /// Count only retained operations so checking the payload budget stays constant time.
    deferred_edits: usize,
    repairs: HashSet<ChunkPos>,
}

impl NetSession {
    /// Revisit resident stacks using the ordered subscription, never a guessed packet lifetime.
    pub(in crate::net) fn project_minimap(
        session: Res<'_, Self>,
        mut projection: MapProjection<'_, '_>,
    ) {
        let terrain = &session.terrain;
        projection.advance(|key| {
            if terrain.retiring.contains(&key) {
                return None;
            }
            terrain.subscriptions.current(key)
        });
    }

    /// Release packets which overtook the ordered control, still checking the current lifetime.
    pub(super) fn open_column(
        &mut self,
        world: &mut World,
        key: [i32; 2],
        subscription: u64,
    ) -> Result<(), String> {
        for stream in self
            .terrain
            .subscriptions
            .open(IVec2::from_array(key), subscription)?
        {
            self.terrain_frame(world, stream)?;
        }
        Ok(())
    }

    /// Validates terrain against the negotiated registry before modifying the mirror.
    pub(super) fn terrain_frame(
        &mut self,
        world: &mut World,
        stream: StreamS2C,
    ) -> Result<(), String> {
        let epoch = self.epoch;
        let inbox = &mut self.terrain;
        // Admit only the active lifetime, before spending a worker slot or touching a revision.
        let Some(stream) = inbox.subscriptions.admit(stream, epoch)? else {
            return Ok(());
        };
        let max_id =
            world.resource::<Blocks>().0.state_count().saturating_sub(1) as u16;
        match stream {
            StreamS2C::Column(packet) if Some(packet.epoch) == epoch => {
                if inbox.decoding.len() >= 64 {
                    return Err("too many terrain packets pending".into());
                }
                let key = IVec2::from_array(packet.key);
                // One job decodes an entire packet, including all uniform runs.
                let task = AsyncComputeTaskPool::get()
                    .spawn(async move { packet.decode(max_id) });
                inbox.decoding.push((key, task));
            },
            StreamS2C::ChunkSnapshot(snapshot)
                if epoch == Some(snapshot.epoch) =>
            {
                let pos = ChunkPos(snapshot.pos.into());
                let revision = ChunkRevision(snapshot.rev);
                // A superseded worker owns no world state and can be cancelled by dropping it.
                if inbox
                    .pending
                    .get(&pos)
                    .is_none_or(|(rev, _)| rev.0 < revision.0)
                {
                    let task = AsyncComputeTaskPool::get()
                        .spawn(async move { snapshot.decode(max_id) });
                    inbox.pending.insert(pos, (revision, task));
                }
            },
            StreamS2C::ChunkDelta(delta) if epoch == Some(delta.epoch) => {
                // Validate the whole operation list before touching a replicated revision.
                let pos = ChunkPos(delta.pos.into());
                let invalid = delta.edits.iter().any(|&(index, edit)| {
                    // Covers must resolve to a supported aquatic volume, not merely a valid ID.
                    usize::from(index) >= Chunk::VOLUME
                        || match edit {
                            voxel_chunk::CellEdit::Set(id) => id.0 > max_id,
                            voxel_chunk::CellEdit::SetOverlay(id) => {
                                id.0 > max_id
                                    || !world
                                        .resource::<Blocks>()
                                        .0
                                        .waterloggable(id)
                            },
                            voxel_chunk::CellEdit::RemoveOverlay => false,
                        }
                });
                if !pos.in_world() || delta.new_rev <= delta.base_rev || invalid
                {
                    return Err("invalid terrain delta".into());
                }
                let epoch = delta.epoch;
                if !inbox.accept_delta(world, pos, delta) {
                    // A replacement snapshot covers any suffix that exceeded the queue budget.
                    self.enqueue_control(ControlC2S::RequestChunkResync {
                        epoch,
                        pos: pos.0.to_array(),
                    })?;
                }
            },
            _ => {},
        }
        Ok(())
    }

    /// Replay each contiguous suffix before the first frame that can see its baseline.
    pub(super) fn replay_deltas(
        &mut self,
        world: &mut World,
    ) -> Result<(), String> {
        let inbox = &mut self.terrain;
        let mut requests = Vec::new();
        inbox.deferred.retain(|&(pos, _), delta| {
            // The reliable baseline may still be on another stream or behind the frame budget.
            if inbox.retiring.contains(&pos.0.xz()) {
                return true;
            }
            let Some(revision) = world
                .resource::<ChunkMap>()
                .0
                .get(&pos)
                .and_then(|&entity| world.get::<ChunkRevision>(entity))
            else {
                return true;
            };
            // A newer snapshot subsumes earlier deltas. A missing predecessor can
            // still arrive independently, so retain the suffix while requesting repair.
            if revision.0 >= delta.new_rev
                || inbox.subscriptions.commit_delta(world, pos, delta)
            {
                // Replaying and superseding a delta both release its payload budget.
                inbox.deferred_edits -= delta.edits.len();
                inbox.repairs.remove(&pos);
                return false;
            }
            if inbox.repairs.insert(pos) {
                requests.push(ControlC2S::RequestChunkResync {
                    epoch: delta.epoch,
                    pos: delta.pos,
                });
            }
            true
        });
        for request in requests {
            self.enqueue_control(request)?;
        }
        Ok(())
    }
}

impl TerrainInbox {
    /// Limit both retirement and installation across all packets in one client update.
    const COLUMNS_PER_FRAME: usize = 8;

    /// Apply an edit immediately or hold it for its base, returning false if a replacement is needed.
    fn accept_delta(
        &mut self,
        world: &mut World,
        pos: ChunkPos,
        delta: ChunkDelta,
    ) -> bool {
        // Never let a returning subscription edit an old entity awaiting retirement.
        if !self.retiring.contains(&pos.0.xz())
            && self.subscriptions.commit_delta(world, pos, &delta)
        {
            return true;
        }
        let key = (pos, delta.base_rev);
        if self.deferred.contains_key(&key) {
            return true;
        }
        // Bound both the revision count and total edit payload, even before a
        // server has delivered the first baseline for a subscription.
        if self.deferred.len() >= MAX_PENDING_DELTAS
            || self.deferred_edits + delta.edits.len() > Chunk::VOLUME
        {
            return false;
        }
        self.deferred_edits += delta.edits.len();
        self.deferred.insert(key, delta);
        true
    }

    /// Share the same bounded installation path for local Arcs and decoded network data.
    pub(super) fn enqueue(&mut self, column: ColumnData) -> Result<(), String> {
        if self.ready.len() >= 128 {
            return Err("too many columns pending installation".into());
        }
        self.ready.push_back(column);
        Ok(())
    }

    /// Applies completed baselines after controls have had a chance to cancel evicted work.
    pub(super) fn install_ready(
        &mut self,
        world: &mut World,
    ) -> Result<(), String> {
        // Retire workers as they complete rather than waiting for the first job in the batch.
        let mut index = 0;
        while index < self.decoding.len() {
            let Some((_, task)) = self.decoding.get_mut(index) else {
                break;
            };
            if let Some(data) = check_ready(task) {
                drop(self.decoding.swap_remove(index));
                self.enqueue(data.map_err(|e| e.to_string())?)?;
            } else {
                index += 1;
            }
        }
        // Clear previous revisions before installing a returning column in the same frame.
        self.retire(world);
        for _ in 0..Self::COLUMNS_PER_FRAME {
            let Some(data) = self.ready.pop_front() else {
                break;
            };
            let [x, z] = data.key;
            let key = IVec2::new(x, z);
            // One whole-column notification suffices even for a packet with 116 layers.
            let mut changed = false;
            for (y, (rev, chunk)) in (data.start..).zip(data.layers) {
                let pos = ChunkPos(IVec3::new(x, y, z));
                changed |= RemoteChunks(world).install_snapshot(
                    pos,
                    ChunkRevision(rev),
                    chunk,
                );
            }
            // A split baseline can arrive in either order. Later fragments retain its metadata.
            if let Some(tile) = data.biomes {
                changed |= world.resource::<ChunkMap>().0.biomes(key).is_none();
                world.resource_mut::<ChunkMap>().0.set_biomes(key, tile);
            }
            if changed {
                self.subscriptions.installed(world, key);
            }
            // Dense columns can arrive in several packets in arbitrary order.
            let map = world.resource::<ChunkMap>();
            if map.0.column_len(key) == voxel_chunk::SkyScan::LAYERS {
                self.requests.installed(key);
            }
        }
        let mut result = Ok(());
        self.pending.retain(|&pos, (rev, task)| {
            // A replacement snapshot must wait for its old entity to leave the mirror.
            if self.retiring.contains(&pos.0.xz()) {
                return true;
            }
            match check_ready(task) {
                None => return true,
                // The mirror checks its installed revision, including any intervening deltas.
                Some(Ok(chunk)) => {
                    if RemoteChunks(world).install_snapshot(
                        pos,
                        *rev,
                        Arc::new(chunk),
                    ) {
                        self.subscriptions.installed(world, pos.0.xz());
                    }
                },
                Some(Err(error)) => result = Err(error.to_string()),
            }
            false
        });
        result
    }

    /// Cancels pending work before evicting the corresponding resident chunks.
    pub(super) fn unload(&mut self, world: &mut World, keys: Vec<[i32; 2]>) {
        // A pending decoder must never reintroduce a departed column.
        let keys: HashSet<_> =
            keys.into_iter().map(IVec2::from_array).collect();
        self.decoding.retain(|(key, _)| !keys.contains(key));
        self.ready
            .retain(|column| !keys.contains(&IVec2::from_array(column.key)));
        // The mirror can linger for several retirement frames. Its map lifetime ends now.
        if let Some(mut map) = world.get_resource_mut::<ExploredMap>() {
            for &key in &keys {
                map.retire(key);
            }
        }
        let chunks = &world.resource::<ChunkMap>().0;
        for key in &keys {
            // Queue only live columns, so duplicate or empty unloads use no extra space.
            if chunks.column_len(*key) != 0 {
                self.retiring.insert(*key);
            }
            self.subscriptions.close(*key);
            self.requests.forget(key);
        }

        self.pending.retain(|pos, _| !keys.contains(&pos.0.xz()));
        // Reopened columns can reuse revision numbers, never a previous subscription's edits.
        self.deferred.retain(|(pos, _), delta| {
            if keys.contains(&pos.0.xz()) {
                self.deferred_edits -= delta.edits.len();
                return false;
            }
            true
        });
        self.repairs.retain(|pos| !keys.contains(&pos.0.xz()));
    }

    /// Spend one retirement budget across every unload control received in this poll.
    fn retire(&mut self, world: &mut World) {
        if self.retiring.is_empty() {
            return;
        }
        // Prioritize all incoming columns in this frame, then individual resyncs.
        let mut keys: Vec<_> = self
            .ready
            .iter()
            .take(Self::COLUMNS_PER_FRAME)
            .map(|column| IVec2::from_array(column.key))
            .chain(self.pending.keys().map(|pos| pos.0.xz()))
            .filter(|key| self.retiring.remove(key))
            .take(Self::COLUMNS_PER_FRAME)
            .collect();
        let spare = Self::COLUMNS_PER_FRAME - keys.len();
        keys.extend(self.retiring.extract_if(|_| true).take(spare));
        let chunks = &world.resource::<ChunkMap>().0;
        let coords: Vec<_> = keys
            .into_iter()
            .flat_map(|key| chunks.column(key))
            .collect();
        RemoteChunks(world).unload(&coords);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Early packets must stay bounded and never cross a subscription lifetime.
    #[test]
    fn deferred_edits_obey_both_budgets_and_expire_on_unload() {
        use voxel_block::BlockId;
        use voxel_chunk::CellEdit;
        let mut inbox = TerrainInbox::default();
        let mut world = World::new();
        world.init_resource::<ChunkMap>();
        let pos = ChunkPos::default();
        let delta = |base, size| {
            ChunkDelta::builder()
                .epoch(ChunkEpoch(1))
                .pos(pos.0.to_array())
                .base_rev(base)
                .new_rev(base + 1)
                .edits(vec![(0, CellEdit::Set(BlockId(1))); size])
                .build()
        };
        assert!(inbox.accept_delta(&mut world, pos, delta(0, Chunk::VOLUME)));
        assert!(!inbox.accept_delta(&mut world, pos, delta(1, 1)));
        inbox.unload(&mut world, vec![[0, 0]]);
        assert_eq!(inbox.deferred_edits, 0);
        for rev in 0..MAX_PENDING_DELTAS as u64 {
            assert!(inbox.accept_delta(&mut world, pos, delta(rev, 1)));
        }
        assert!(!inbox.accept_delta(
            &mut world,
            pos,
            delta(MAX_PENDING_DELTAS as u64, 1)
        ));
        // Duplicates need no new slot or repair even when the queue is full.
        assert!(inbox.accept_delta(&mut world, pos, delta(0, 1)));
        assert_eq!(inbox.deferred_edits, MAX_PENDING_DELTAS);
        inbox.unload(&mut world, vec![[0, 0]]);
        assert!(inbox.deferred.is_empty());
        assert_eq!(inbox.deferred_edits, 0);
    }

    /// Retire at most a batch across all controls, replacing a returning column before reuse.
    #[test]
    fn rapid_return_replaces_the_retired_baseline_even_at_a_lower_revision() {
        use voxel_block::BlockId;
        let mut inbox = TerrainInbox::default();
        let mut world = World::new();
        world.init_resource::<ChunkMap>();
        let air = Arc::new(Chunk::Uniform(BlockId::AIR));
        for x in 0..24 {
            RemoteChunks(&mut world).install_snapshot(
                ChunkPos(IVec3::X * x),
                ChunkRevision(9),
                Arc::clone(&air),
            );
        }
        for start in [0, 12] {
            inbox.unload(
                &mut world,
                (start..start + 12).map(|x| [x, 0]).collect(),
            );
        }
        inbox.install_ready(&mut world).unwrap();
        let remaining = &world.resource::<ChunkMap>().0;
        assert_eq!(remaining.len(), 16);
        let (&pos, &old) = remaining.iter().next().unwrap();
        let key = pos.0.xz().to_array();
        inbox
            .enqueue(
                ColumnData::builder()
                    .key(key)
                    .start(0)
                    .layers(vec![(1, Arc::new(Chunk::Uniform(BlockId(1))))])
                    .build(),
            )
            .unwrap();
        inbox.install_ready(&mut world).unwrap();
        let new = world.resource::<ChunkMap>().0[&pos];
        assert_ne!(new, old);
        assert_eq!(world.get::<ChunkRevision>(new), Some(&ChunkRevision(1)));
        inbox.install_ready(&mut world).unwrap();
        let map = &world.resource::<ChunkMap>().0;
        assert_eq!(map.len(), 1);
        assert_eq!(map[&pos], new);
    }
}
