//! Revision-aware background decoding for the replicated terrain mirror.

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};
use voxel_assets::Blocks;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_protocol::*;
use voxel_world::{ChunkRevision, RemoteChunks};

#[derive(Default)]
pub(super) struct TerrainInbox {
    pending:
        HashMap<ChunkPos, (ChunkRevision, Task<Result<Chunk, ProtocolError>>)>,
}

impl TerrainInbox {
    /// Validates terrain against the negotiated registry before modifying the mirror.
    pub(super) fn receive(
        &mut self,
        world: &mut World,
        epoch: Option<ChunkEpoch>,
        stream: StreamS2C,
        controls: &mut VecDeque<ControlC2S>,
    ) -> Result<(), String> {
        let max_id =
            world.resource::<Blocks>().0.state_count().saturating_sub(1) as u16;
        match stream {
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
                if delta.edits.iter().any(|&(index, id)| {
                    id > max_id
                        || usize::from(index) >= voxel_chunk::Chunk::VOLUME
                }) {
                    return Err("invalid terrain delta".into());
                }
                let pos = ChunkPos(delta.pos.into());
                if !RemoteChunks(world).apply_delta(
                    pos,
                    ChunkRevision(delta.base_rev),
                    ChunkRevision(delta.new_rev),
                    &delta.edits,
                ) {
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

    /// Applies completed baselines after controls have had a chance to cancel evicted work.
    pub(super) fn install_ready(
        &mut self,
        world: &mut World,
    ) -> Result<(), String> {
        let mut result = Ok(());
        self.pending.retain(|&pos, (rev, task)| {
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
    pub(super) fn unload(&mut self, world: &mut World, coords: &[ChunkPos]) {
        for pos in coords {
            self.pending.remove(pos);
        }
        RemoteChunks(world).unload(coords);
    }
}
