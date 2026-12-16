//! Per-column encoding and partial transfers under backpressure.
use super::*;
use voxel_world::{QueuedOutcome, TaskOutcome};

type EncodedColumn = Result<(Vec<StreamS2C>, u64), ProtocolError>;

/// Retain an unsent suffix across backpressure without serializing it a second time.
enum ColumnFrames {
    // Use the same queue and execution clock as terrain workers.
    Encoding(Task<QueuedOutcome<EncodedColumn>>),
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
        // Compute the complete framed byte count on the worker, once per encoded version.
        let task =
            TaskOutcome::spawn_with_wait(tracing::Span::none(), move || {
                let frames = column.encode_for(epoch, subscription)?;
                let mut bytes = 0;
                for frame in &frames {
                    bytes += frame.frame_len()? as u64;
                }
                Ok((frames, bytes))
            });
        Self {
            revisions,
            frames: ColumnFrames::Encoding(task),
        }
    }

    /// Distinguish a worker slot from a suffix blocked on transport capacity.
    pub(super) fn ready_frames(&self) -> Option<usize> {
        match &self.frames {
            ColumnFrames::Encoding(_) => None,
            ColumnFrames::Ready(frames) => Some(frames.len()),
        }
    }

    /// Collect a finished worker once, independently of whether its connection can send.
    pub(super) fn collect(
        &mut self,
        metrics: &mut ServerTickMetrics,
    ) -> Result<(), NetError> {
        if let ColumnFrames::Encoding(task) = &mut self.frames
            && let Some(result) = check_ready(task)
        {
            // Charge only the transition to Ready, never a retry of a blocked suffix.
            let (wait, encoded) = result.value.map_err(NetError::Transport)?;
            let (frames, bytes) = encoded?;
            let report = &mut metrics.current;
            report.encoding.completed += 1;
            report.encoding.wait += wait;
            report.encoding.run += result.elapsed;
            report.columns.encoded_bytes += bytes;
            self.frames = ColumnFrames::Ready(frames.into());
        }
        Ok(())
    }

    /// Send only ready frames in request order, keeping the first refused frame intact.
    pub(super) fn drain(
        &mut self,
        ctx: &mut ChunkDelivery<'_, '_, '_>,
    ) -> Result<bool, NetError> {
        let ColumnFrames::Ready(frames) = &mut self.frames else {
            return Ok(false);
        };
        while let Some(frame) = frames.front() {
            ctx.host.send_stream_ref(ctx.conn, frame)?;
            frames.pop_front();
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use std::time::{Duration, Instant};
    use voxel_assets::ContentRules;
    use voxel_block::BlockId;
    use voxel_chunk::Chunk;
    use voxel_net::{ClientEvent, NetClient, ServerMux, local_pair};
    use voxel_world::ChunkRevision;

    /// Admit a peer on a one-slot link, then finish four real encodes before the first poll.
    fn peer_with_finished_encodes() -> (App, impl NetClient, [IVec2; 4]) {
        let mut rules = ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        rules.worldgen.0 =
            include_str!("../../../voxel-worldgen/tests/fixtures/flat.json")
                .into();
        let (host, mut client) = local_pair(1);
        let mut app = ServerConfig::builder()
            .world_name("pressure".into())
            .seed(1)
            .view_radius(1)
            .build()
            .into_app(
                rules,
                crate::ServerTransport::Integrated(ServerMux::new(host)),
            )
            .unwrap();
        app.update();
        let identity = app.world().resource::<crate::sessions::WorldIdentity>();
        let center = ChunkPos::from_world(identity.spawn.floor().as_ivec3())
            .0
            .0
            .xz();
        client
            .send_control(ControlC2S::Hello {
                content_digest: identity.digest,
                player_id: PlayerId::new("pressure").unwrap(),
                display_name: "pressure".into(),
                view_radius: 1,
            })
            .unwrap();
        let world = app.world_mut();
        world
            .run_system_once(crate::sessions::SessionContext::poll)
            .unwrap();
        let conn = ConnectionId(0);
        let mut sessions = world.resource_mut::<ServerSessions>();
        let peer = sessions.peers.get_mut(&conn).unwrap();
        assert!(!peer.controls.is_empty());
        let chunks = &mut peer.session.as_mut().unwrap().chunks;
        chunks.last_center = Some(center);
        let keys = [
            center,
            center + IVec2::X,
            center + IVec2::Y,
            center - IVec2::X,
        ];
        for (id, key) in keys.into_iter().enumerate() {
            let column = ColumnData::builder()
                .key(key.to_array())
                .start(0)
                .layers(vec![(0, Arc::new(Chunk::Uniform(BlockId::AIR)))])
                .build();
            chunks.pending.push_back(key);
            chunks.jobs.insert(
                key,
                ColumnJob::start(
                    chunks.epoch,
                    id as u64,
                    column,
                    Box::new([0]),
                ),
            );
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        for job in chunks.jobs.values() {
            let ColumnFrames::Encoding(task) = &job.frames else {
                panic!("fresh job already collected");
            };
            while !task.is_finished() {
                assert!(Instant::now() < deadline, "encoder did not finish");
                std::thread::yield_now();
            }
        }
        (app, client, keys)
    }

    /// Collect even when controls own the next free slot, without letting terrain overtake them.
    #[test]
    fn pending_controls_do_not_hide_completed_encodes() {
        let (mut app, mut client, _) = peer_with_finished_encodes();
        let mut events = Vec::new();
        client.poll_events(&mut events);
        assert_eq!(events.len(), 1);
        events.clear();
        app.world_mut()
            .run_system_once(ChunkSyncContext::replicate)
            .unwrap();
        client.poll_events(&mut events);
        assert!(events.is_empty(), "terrain overtook a pending control");
        let first = app.world().resource::<ServerTickMetrics>().snapshot();
        assert_eq!(first.encoding.completed, 4);
        assert!(first.columns.encoded_bytes > 0);
    }

    /// A full first send must not conceal later completions or duplicate bytes on retry.
    #[test]
    fn completed_encodes_wait_for_capacity_in_request_order() {
        let (mut app, mut client, keys) = peer_with_finished_encodes();
        let world = app.world_mut();
        let mut events = Vec::new();
        let conn = ConnectionId(0);
        // Drain application controls but keep the last one on the wire for five Full retries.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !world.resource::<ServerSessions>().peers[&conn]
            .controls
            .is_empty()
        {
            assert!(Instant::now() < deadline, "control queue did not drain");
            client.poll_events(&mut events);
            world
                .run_system_once(crate::sessions::SessionContext::poll)
                .unwrap();
        }
        for _ in 0..5 {
            world.run_system_once(ChunkSyncContext::replicate).unwrap();
            let peer = &world.resource::<ServerSessions>().peers[&conn];
            let chunks = &peer.session.as_ref().unwrap().chunks;
            assert_eq!(chunks.backlog(), (0, 0, 4));
            assert_eq!(chunks.pending, keys);
            assert_eq!(
                world
                    .resource::<ServerTickMetrics>()
                    .current
                    .encoding
                    .completed,
                4
            );
        }
        let first = world.resource::<ServerTickMetrics>().snapshot();
        assert!(first.encoding.wait > Duration::ZERO);
        assert!(first.encoding.run > Duration::ZERO);
        client.poll_events(&mut events);
        events.clear();
        let mut bytes = 0;
        for key in keys {
            world.run_system_once(ChunkSyncContext::replicate).unwrap();
            client.poll_events(&mut events);
            let [ClientEvent::Stream(frame @ StreamS2C::Column(packet))] =
                events.as_slice()
            else {
                panic!("expected one column");
            };
            assert_eq!(packet.key, key.to_array());
            bytes += encode_frame(frame).unwrap().len() as u64;
            events.clear();
        }
        let sent = world.resource::<ServerTickMetrics>().snapshot();
        assert_eq!(sent.encoding.completed, 4);
        assert_eq!(sent.encoding.wait, first.encoding.wait);
        assert_eq!(sent.encoding.run, first.encoding.run);
        assert_eq!(sent.columns.encoded_bytes, bytes);
        assert_eq!(sent.columns.encoded_bytes, first.columns.encoded_bytes);
    }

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
        for rev in 1..=(MAX_PENDING_DELTAS * 2) {
            peer.edited(&ChunkEdited {
                pos: ChunkPos::default(),
                rev: ChunkRevision(rev as u64),
                edits: vec![],
            });
        }
        assert!(peer.jobs.contains_key(&key));
        assert_eq!(peer.deltas.len(), MAX_PENDING_DELTAS);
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
