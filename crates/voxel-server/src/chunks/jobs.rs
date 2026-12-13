//! Per-column encoding and partial transfers under backpressure.
use super::*;

/// Retain an unsent suffix across backpressure without serializing it a second time.
enum ColumnFrames {
    Encoding(Task<Result<Vec<StreamS2C>, ProtocolError>>),
    Ready(VecDeque<StreamS2C>),
}

pub(crate) struct ColumnJob {
    pub(super) revisions: Box<[u64]>,
    frames: ColumnFrames,
}

impl ColumnJob {
    /// Compress on a worker, retaining the captured revisions for a successful transfer.
    pub(super) fn start(
        epoch: ChunkEpoch,
        subscription: u64,
        column: ColumnData,
        revisions: Box<[u64]>,
    ) -> Self {
        let task = AsyncComputeTaskPool::get()
            .spawn(async move { column.encode_for(epoch, subscription) });
        Self {
            revisions,
            frames: ColumnFrames::Encoding(task),
        }
    }

    /// Send the available suffix. A full transport keeps the first unsent frame intact.
    pub(super) fn drain(
        &mut self,
        ctx: &mut ChunkDelivery<'_, '_, '_>,
    ) -> Result<bool, NetError> {
        if let ColumnFrames::Encoding(task) = &mut self.frames {
            let Some(result) = check_ready(task) else {
                return Ok(false);
            };
            self.frames = ColumnFrames::Ready(result?.into());
        }
        if let ColumnFrames::Ready(frames) = &mut self.frames {
            while let Some(frame) = frames.front() {
                ctx.host.send_stream_ref(ctx.conn, frame)?;
                frames.pop_front();
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_world::ChunkRevision;

    /// Repeated overflow queues one repair and leaves even a partly delivered baseline intact.
    #[test]
    fn encoding_overflow_waits_for_the_original_job() {
        let key = IVec2::ZERO;
        let mut peer = ChunkReplicator::new(ChunkEpoch(1), 4);
        peer.subscriptions.insert(key, 0);
        peer.pending.push_back(key);
        peer.jobs.insert(
            key,
            ColumnJob {
                revisions: vec![0; SkyScan::LAYERS].into_boxed_slice(),
                frames: ColumnFrames::Ready(VecDeque::new()),
            },
        );
        for rev in 1..=(ChunkReplicator::DELTA_LIMIT * 2) {
            peer.edited(&ChunkEdited {
                pos: ChunkPos::default(),
                rev: ChunkRevision(rev as u64),
                edits: vec![],
            });
        }
        assert!(peer.jobs.contains_key(&key));
        assert_eq!(peer.deltas.len(), ChunkReplicator::DELTA_LIMIT);
        assert!(
            peer.deltas
                .iter()
                .enumerate()
                .all(|(i, d)| d.base_rev == i as u64)
        );
        peer.refill();
        assert_eq!(peer.pending.len(), 1);
        assert_eq!(peer.repairs.len(), 1);
        peer.pending.pop_front();
        let job = peer.jobs.remove(&key).expect("completed transfer");
        peer.installed.insert(key, job.revisions);
        peer.refill();
        assert_eq!(peer.pending.front(), Some(&key));
        assert!(peer.repairs.is_empty());
    }
}
