//! Revision-aware background decoding for the replicated terrain mirror.

use super::NetSession;
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_player::{LocalPlayer, Look, PhysicsPos};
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
}

impl TerrainInbox {
    /// Limit both retirement and installation across all packets in one client update.
    const COLUMNS_PER_FRAME: usize = 8;

    /// Release packets which overtook the ordered control, still checking the current lifetime.
    pub(super) fn open(
        &mut self,
        world: &mut World,
        epoch: ChunkEpoch,
        key: [i32; 2],
        subscription: u64,
        controls: &mut VecDeque<ControlC2S>,
    ) -> Result<(), String> {
        for stream in self
            .subscriptions
            .open(IVec2::from_array(key), subscription)?
        {
            self.receive(world, Some(epoch), stream, controls)?;
        }
        Ok(())
    }

    /// Validates terrain against the negotiated registry before modifying the mirror.
    pub(super) fn receive(
        &mut self,
        world: &mut World,
        epoch: Option<ChunkEpoch>,
        stream: StreamS2C,
        controls: &mut VecDeque<ControlC2S>,
    ) -> Result<(), String> {
        // Admit only the active lifetime, before spending a worker slot or touching a revision.
        let Some(stream) = self.subscriptions.admit(stream, epoch)? else {
            return Ok(());
        };
        let max_id =
            world.resource::<Blocks>().0.state_count().saturating_sub(1) as u16;
        match stream {
            StreamS2C::Column(packet) if Some(packet.epoch) == epoch => {
                if self.decoding.len() >= 64 {
                    return Err("too many terrain packets pending".into());
                }
                let key = IVec2::from_array(packet.key);
                // One job decodes an entire packet, including all uniform runs.
                let task = AsyncComputeTaskPool::get()
                    .spawn(async move { packet.decode(max_id) });
                self.decoding.push((key, task));
            },
            StreamS2C::ChunkSnapshot(snapshot)
                if epoch == Some(snapshot.epoch) =>
            {
                let pos = ChunkPos(snapshot.pos.into());
                let revision = ChunkRevision(snapshot.rev);
                // A superseded worker owns no world state and can be cancelled by dropping it.
                if self
                    .pending
                    .get(&pos)
                    .is_none_or(|(rev, _)| rev.0 < revision.0)
                {
                    let task = AsyncComputeTaskPool::get()
                        .spawn(async move { snapshot.decode(max_id) });
                    self.pending.insert(pos, (revision, task));
                }
            },
            StreamS2C::ChunkDelta(delta) if epoch == Some(delta.epoch) => {
                // Validate the whole operation list before touching a replicated revision.
                if delta.edits.iter().any(|&(index, edit)| {
                    matches!(edit, voxel_chunk::CellEdit::Set(id) if id.0 > max_id)
                        || usize::from(index) >= voxel_chunk::Chunk::VOLUME
                }) {
                    return Err("invalid terrain delta".into());
                }
                let pos = ChunkPos(delta.pos.into());
                // A departed revision cannot serve as the base of a returning column.
                if self.retiring.contains(&pos.0.xz())
                    || !RemoteChunks(world).apply_delta(
                        pos,
                        ChunkRevision(delta.base_rev),
                        ChunkRevision(delta.new_rev),
                        &delta.edits,
                    )
                {
                    // Independent bulk streams can deliver a delta before its base.
                    controls.push_back(ControlC2S::RequestChunkResync {
                        epoch: delta.epoch,
                        pos: delta.pos,
                    });
                }
            },
            _ => {},
        }
        Ok(())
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
            for (y, (rev, chunk)) in (data.start..).zip(data.layers) {
                let pos = ChunkPos(IVec3::new(x, y, z));
                RemoteChunks(world).install_snapshot(
                    pos,
                    ChunkRevision(rev),
                    chunk,
                );
            }
            // A split baseline can arrive in either order. Later fragments retain its metadata.
            if let Some(tile) = data.biomes {
                world.resource_mut::<ChunkMap>().0.set_biomes(key, tile);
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
                Some(Ok(chunk)) => RemoteChunks(world).install_snapshot(
                    pos,
                    *rev,
                    Arc::new(chunk),
                ),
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
