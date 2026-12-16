//! Fixed-step headless loads with independent local and QUIC connections.

// Unexpected wire events must fail these integration tests with their decoded payload.
#![allow(clippy::panic)]

// Use the same bounded simulation on both peers.
use super::*;
use bevy::time::TimeUpdateStrategy;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};
use typed_builder::TypedBuilder;
use voxel_block::{BlockId, Face};
use voxel_inventory::ItemStack;
use voxel_server::ServerPlayer;
use voxel_server::metrics::{Phase, ServerTickMetrics};
use voxel_world::{ChunkMap, ChunkPlanner, ReadVoxels};

const TICKS: u32 = 128;
const STEP: Duration = voxel_core::DayTime::TICK;
const CHEST: IVec3 = IVec3::new(17, 240, 16);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Traffic {
    control_bytes: usize,
    stream_bytes: usize,
    datagram_bytes: usize,
}

/// Each real local link uses connection zero internally; its index is the server-wide ID.
pub(super) struct MeteredServer {
    links: Vec<LocalServer>,
    sent: Arc<Mutex<Vec<Traffic>>>,
    // Let a reliable animal baseline alone experience real backpressure in the fixture.
    pub(super) held_spawns: Option<Arc<std::sync::atomic::AtomicUsize>>,
}

impl From<Vec<LocalServer>> for MeteredServer {
    /// Share the same real local queues and byte accounting with wildlife pressure runs.
    fn from(links: Vec<LocalServer>) -> Self {
        Self {
            sent: Arc::new(Mutex::new(vec![Traffic::default(); links.len()])),
            held_spawns: None,
            links,
        }
    }
}

impl NetServer for MeteredServer {
    /// Readdresses incoming events without changing their per-client order.
    fn poll_events(&mut self, out: &mut Vec<ServerEvent>) {
        for (index, link) in self.links.iter_mut().enumerate() {
            let start = out.len();
            link.poll_events(out);
            for event in out.iter_mut().skip(start) {
                let (ServerEvent::Connected(id)
                | ServerEvent::Control { conn: id, .. }
                | ServerEvent::Datagram { conn: id, .. }
                | ServerEvent::Disconnected { conn: id, .. }) = event;
                *id = ConnectionId(index as u64);
            }
        }
    }

    /// Charges only complete control frames accepted by the local queue.
    fn send_control(
        &mut self,
        conn: ConnectionId,
        msg: ControlS2C,
    ) -> Result<(), NetError> {
        if matches!(msg, ControlS2C::AnimalSpawned { .. })
            && let Some(held) = &self.held_spawns
            && held
                .try_update(
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                    |n| (n > 0).then_some(n + 1),
                )
                .is_ok()
        {
            return Err(NetError::Full);
        }
        let size = encode_frame(&msg).expect("valid outbound control").len();
        let index = conn.0 as usize;
        self.links
            .get_mut(index)
            .expect("connected link")
            .send_control(ConnectionId(0), msg)
            .expect("control delivery");
        self.sent
            .lock()
            .expect("meter")
            .get_mut(index)
            .expect("connected meter")
            .control_bytes += size;
        Ok(())
    }

    /// Charges the compressed bulk message with its actual envelope and length prefix.
    fn send_stream_ref(
        &mut self,
        conn: ConnectionId,
        msg: &StreamS2C,
    ) -> Result<(), NetError> {
        let size = encode_frame(msg).expect("valid outbound stream").len();
        let index = conn.0 as usize;
        self.links
            .get_mut(index)
            .expect("connected link")
            .send_stream_ref(ConnectionId(0), msg)
            .expect("stream delivery");
        self.sent
            .lock()
            .expect("meter")
            .get_mut(index)
            .expect("connected meter")
            .stream_bytes += size;
        Ok(())
    }

    /// Counts shared encoded datagrams separately for every actual recipient.
    fn send_encoded_datagram(
        &mut self,
        conn: ConnectionId,
        msg: &EncodedDatagram,
    ) -> Result<(), NetError> {
        let index = conn.0 as usize;
        self.links
            .get_mut(index)
            .expect("connected link")
            .send_encoded_datagram(ConnectionId(0), msg)
            .expect("datagram delivery");
        self.sent
            .lock()
            .expect("meter")
            .get_mut(index)
            .expect("connected meter")
            .datagram_bytes += msg.len();
        Ok(())
    }

    /// Propagates a close so the receiving client can fail the health check.
    fn disconnect(&mut self, conn: ConnectionId, reason: String) {
        self.links
            .get_mut(conn.0 as usize)
            .expect("connected link")
            .disconnect(ConnectionId(0), reason);
    }

    /// Shuts down each independent framed transport.
    fn shutdown(&mut self) {
        for link in &mut self.links {
            link.shutdown();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Load {
    Explore,
    Build,
    QuicBuild,
}

impl Load {
    /// Defines distinct exploration routes and two rows of builders facing their own edit cells.
    fn origin(self, i: usize) -> IVec3 {
        match self {
            Self::Explore => IVec3::new(28 + 192 * i as i32, 240, 16),
            // Eight builders per row keep all sixteen in reach of the shared chest.
            Self::QuicBuild => IVec3::new(
                14 + (i % 8) as i32,
                240,
                if i < 8 { 14 } else { 18 },
            ),
            Self::Build => IVec3::new(
                13 + (i % 6) as i32,
                240,
                if i < 6 { 14 } else { 18 },
            ),
        }
    }

    /// Assigns each builder two distinct reachable targets on the outside of their row.
    fn edit_cell(self, player: usize, distance: i32) -> IVec3 {
        let offset = if self.origin(player).z < CHEST.z {
            -distance
        } else {
            distance
        };
        self.origin(player) + IVec3::Z * offset
    }
}

#[derive(TypedBuilder)]
struct StressHarness<C: NetClient> {
    app: App,
    clients: Vec<Client<C>>,
    #[builder(default)]
    sent: Option<Arc<Mutex<Vec<Traffic>>>>,
    load: Load,
    dirt: BlockId,
}

impl StressHarness<LocalClient> {
    /// Authenticates every client against the shipped pack before positioning the fixtures.
    fn new(load: Load, count: usize) -> Self {
        let rules = fixture_rules();
        let fingerprint = digest(&rules);
        let (links, clients): (Vec<_>, Vec<_>) = (0..count)
            .map(|i| {
                let (link, io) = local_pair(2048);
                (link, Client::hello(io, &format!("player{i}"), fingerprint))
            })
            .unzip();
        // Construct one meter per admitted link for either stress workload.
        let endpoint = MeteredServer::from(links);
        let sent = Arc::clone(&endpoint.sent);
        Self::with_transport(
            load,
            rules,
            ServerTransport::Custom(Box::new(endpoint)),
            clients,
            Some(sent),
        )
    }
}

impl<C: NetClient> StressHarness<C> {
    /// Waits for every asynchronous handshake before moving the authoritative fixtures.
    fn with_transport(
        load: Load,
        rules: ContentRules,
        transport: ServerTransport,
        clients: Vec<Client<C>>,
        sent: Option<Arc<Mutex<Vec<Traffic>>>>,
    ) -> Self {
        let dirt = rules
            .blocks
            .0
            .default_state(rules.blocks.0.block_by_name("dirt").expect("dirt"));
        let count = clients.len();
        let mut app = config()
            .into_app(rules, transport)
            .expect("headless server");
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            app.update();
            let world = app.world_mut();
            if world.query::<&ServerPlayer>().iter(world).count() == count {
                break;
            }
            assert!(Instant::now() < deadline, "incomplete handshakes");
            std::thread::sleep(Duration::from_millis(1));
        }
        let world = app.world_mut();
        let items = &world.resource::<voxel_assets::Items>().0;
        let coal = items
            .by_name(&"horizon:coal".parse().expect("name"))
            .expect("coal");
        let material = items
            .block_item(
                world.resource::<voxel_assets::Blocks>().0.state(dirt).block,
            )
            .expect("dirt item");
        let mut online = 0;
        for (mut player, mut transform) in world
            .query::<(&mut ServerPlayer, &mut Transform)>()
            .iter_mut(world)
        {
            let i = player
                .id
                .as_str()
                .strip_prefix("player")
                .expect("fixture ID")
                .parse()
                .expect("index");
            player.motion.position =
                load.origin(i).as_vec3() + Vec3::new(0.5, 0., 0.5);
            transform.translation = player.motion.position;
            if load != Load::Explore {
                player.inventory = [
                    (0, ItemStack::new(material, 2)),
                    (1, ItemStack::new(coal, 4)),
                ]
                .into_iter()
                .collect();
            }
            online += 1;
        }
        assert_eq!(online, count);
        let mut harness = Self::builder()
            .app(app)
            .clients(clients)
            .sent(sent)
            .load(load)
            .dirt(dirt)
            .build();
        harness.warm();
        harness
    }

    /// Waits for actual client baselines, then lays supported walking lanes and a shared chest.
    fn warm(&mut self) {
        let mut pending: Vec<HashSet<_>> = (0..self.clients.len())
            .map(|i| {
                ChunkPlanner::area(
                    ChunkPos::from_world(self.load.origin(i)).0,
                    2.5,
                )
                .map(|p| p.0.to_array())
                .collect()
            })
            .collect();
        // Sum actual received column frames, including their headers, independently of the server.
        let mut baseline_bytes = 0;
        let deadline = Instant::now() + Duration::from_secs(180);
        while pending.iter().any(|p| !p.is_empty()) {
            self.app.update();
            for (client, missing) in self.clients.iter_mut().zip(&mut pending) {
                client.io.poll_events(&mut client.inbox);
                for event in client.inbox.drain(..) {
                    match event {
                        // The metered transport and QUIC both exercise the actual compressed wire.
                        ClientEvent::Stream(
                            ref frame @ StreamS2C::Column(ref packet),
                        ) => {
                            baseline_bytes += encode_frame(frame)
                                .expect("received column")
                                .len()
                                as u64;
                            let column =
                                packet.decode(u16::MAX).expect("full terrain");
                            let [x, z] = column.key;
                            for (y, _) in (column.start..).zip(column.layers) {
                                missing.remove(&[x, y, z]);
                            }
                        },
                        ClientEvent::Stream(StreamS2C::ChunkSnapshot(s)) => {
                            missing.remove(&s.pos);
                        },
                        ClientEvent::Disconnected(_)
                        | ClientEvent::Control(ControlS2C::Reject { .. }) => {
                            panic!("{event:?}")
                        },
                        _ => {},
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "pending baselines: {:?}",
                pending.iter().map(HashSet::len).collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        // All baseline work here ran with the fixed clock stopped. Compare the same columns
        // delivered to many builders with disjoint exploration routes, without a timing race.
        let stats = self.app.world().resource::<ServerTickMetrics>().snapshot();
        assert_eq!(stats[Phase::Fixed].count, 0);
        assert!(stats[Phase::Streaming].count > 0);
        assert!(stats.encoding.completed > 0);
        assert!(stats.encoding.wait > Duration::ZERO);
        assert!(stats.encoding.run > Duration::ZERO);
        assert!(stats.encoding.in_flight_peak > 0);
        assert!(baseline_bytes > 0);
        if self.load == Load::QuicBuild {
            // QUIC workers may have encoded an additional frame not yet delivered.
            assert!(stats.columns.encoded_bytes >= baseline_bytes);
        } else {
            assert_eq!(stats.columns.encoded_bytes, baseline_bytes);
        }
        let duplicate =
            stats.columns.duplicate_ratio().expect("bounded warm-up");
        match self.load {
            Load::Explore => assert!(duplicate < 0.1, "{stats}"),
            Load::Build | Load::QuicBuild => {
                assert!(duplicate > 0.8, "{stats}")
            },
        }
        println!("{:?} warm {stats}", self.load);
        let count = self.clients.len();
        let load = self.load;
        self.app
            .world_mut()
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                let registry = terrain.registry();
                let stone = registry.default_state(
                    registry.block_by_name("stone").expect("stone"),
                );
                let chest = registry.default_state(
                    registry.block_by_name("chest").expect("chest"),
                );
                for i in 0..count {
                    let origin = load.origin(i) - IVec3::Y;
                    for x in -1..=14 {
                        terrain
                            .set_block(origin + IVec3::X * x, stone)
                            .expect("floor");
                    }
                }
                if load != Load::Explore {
                    terrain.set_block(CHEST, chest).expect("install chest");
                }
            })
            .expect("stage terrain");
        // Drain even a separate delta per floor cell at the eight-transfer per-peer budget.
        for _ in 0..32 {
            self.app.update();
            for client in &mut self.clients {
                client.io.poll_events(&mut client.inbox);
                client.inbox.clear();
            }
        }
        if let Some(sent) = &self.sent {
            sent.lock().expect("meter").fill(Traffic::default());
        }
        self.app
            .insert_resource(TimeUpdateStrategy::ManualDuration(STEP));
    }

    /// Queues one input per player and tick, with two placement/mining cycles per builder.
    fn input(&mut self, tick: u32) {
        for (i, client) in self.clients.iter_mut().enumerate() {
            // Real clients resend a bounded, ordered suffix so a late UDP
            // datagram cannot create a permanent hole in the input sequence.
            let first = if self.load == Load::QuicBuild {
                tick.saturating_sub(
                    voxel_protocol::MAX_INPUT_BATCH_FRAMES as u32 - 1,
                )
                .max(1)
            } else {
                tick
            };
            let frames = (first..=tick)
                .map(|seq| {
                    let axis = if self.load == Load::Explore {
                        127
                    } else if seq % 16 < 8 {
                        32
                    } else {
                        -32
                    };
                    // Mirror the far half so builders remain in reach of the chest.
                    let axis = if self.load == Load::QuicBuild && i % 8 >= 4 {
                        -axis
                    } else {
                        axis
                    };
                    PlayerInputFrame::builder()
                        .seq(InputSeq(seq))
                        .wish([axis, 0])
                        .flags(0)
                        .yaw(0.)
                        .pitch(0.)
                        .build()
                })
                .collect();
            client
                .io
                .send_datagram(DatagramC2S::InputBatch { frames })
                .expect("movement input");
            if self.load != Load::Explore {
                // Fresh cells on the second pass keep loose mined items out of the placement volume.
                let distance = if tick <= 64 { 2 } else { 3 };
                let cell = self.load.edit_cell(i, distance).to_array();
                let action = match tick % 64 {
                    1 => Some(ControlC2S::PlaceBlock {
                        target_cell: cell,
                        face: Face::Up.index() as u8,
                        hit_point: [0.5; 3],
                        look_dir: [0., 0., 1.],
                        block_state: self.dirt.0,
                        sneaking: false,
                    }),
                    2 => Some(ControlC2S::StartMining {
                        cell,
                        expected_state: self.dirt.0,
                        tool_slot: 0,
                    }),
                    54 => Some(ControlC2S::FinishMining {
                        cell,
                        expected_state: self.dirt.0,
                    }),
                    _ => None,
                };
                if let Some(msg) = action {
                    client.io.send_control(msg).expect("edit");
                }
                let container = match tick {
                    3 => Some(ControlC2S::OpenContainer {
                        cell: CHEST.to_array(),
                    }),
                    4 => Some(ControlC2S::ContainerAction {
                        op: ContainerOp::Click(ContainerSlot::Player(1)),
                    }),
                    8 | 40 | 72 | 104 => Some(ControlC2S::ContainerAction {
                        op: ContainerOp::Half(ContainerSlot::Chest(0)),
                    }),
                    _ => None,
                };
                if let Some(msg) = container {
                    client.io.send_control(msg).expect("chest action");
                }
            }
        }
    }

    /// Measures a complete server update while keeping client encoding and observation outside it.
    fn run(&mut self) {
        let start = self.app.world().resource::<Time<Fixed>>().elapsed();
        let mut samples = Vec::new();
        let epoch = Instant::now();
        for tick in 1..=TICKS {
            // Pace asynchronous generation and compression at the shipped tick rate.
            std::thread::sleep(
                (epoch + STEP * (tick - 1))
                    .saturating_duration_since(Instant::now()),
            );
            self.input(tick);
            // Give the network worker part of this tick to deliver its UDP input.
            if self.load == Load::QuicBuild {
                std::thread::sleep(Duration::from_millis(2));
            }
            let before = Instant::now();
            self.app.update();
            samples.push(before.elapsed());
            for client in &mut self.clients {
                client.io.poll_events(&mut client.inbox);
            }
        }
        assert_eq!(
            self.app
                .world()
                .resource::<Time<Fixed>>()
                .elapsed()
                .checked_sub(start)
                .expect("monotonic clock"),
            TICKS * STEP
        );
        // Poll the final network deliveries without advancing the measured simulation.
        if self.load == Load::QuicBuild {
            let until = Instant::now() + Duration::from_millis(100);
            while Instant::now() < until {
                for client in &mut self.clients {
                    client.io.poll_events(&mut client.inbox);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.verify_traffic();
        // Check the measured fixed distribution before draining any extra QUIC updates.
        let stats = self.app.world().resource::<ServerTickMetrics>().snapshot();
        assert_eq!(stats[Phase::Fixed].count, TICKS as usize);
        assert_eq!(stats[Phase::Wildlife].count, TICKS as usize);
        assert!(stats[Phase::Fixed].p95 >= stats[Phase::Wildlife].p95);
        assert!(stats[Phase::Update].count > stats[Phase::Fixed].count);
        println!("{:?} {stats}", self.load);
        // The measured window above is exactly TICKS long. QUIC transport
        // may deliver inputs after their poll, so drain at most one redundant
        // window, then require the *final* sequence from every connection.
        let expected = if self.load == Load::QuicBuild {
            for _ in 0..voxel_protocol::MAX_INPUT_BATCH_FRAMES {
                self.app.update();
                let world = self.app.world_mut();
                if world
                    .query::<&ServerPlayer>()
                    .iter(world)
                    .all(|player| player.last_acked_seq == InputSeq(TICKS))
                {
                    break;
                }
            }
            InputSeq(TICKS)
        } else {
            // Local links deliver synchronously. FixedUpdate consumes the
            // input queued by Update of the preceding frame.
            InputSeq(TICKS - 1)
        };
        self.verify_players(expected);
        samples.sort_unstable();
        let [p50, p95, p99] = [50usize, 95, 99].map(|p| {
            *samples
                .get((p * samples.len()).div_ceil(100) - 1)
                .expect("nearest rank")
        });
        println!(
            "{:?} tick ms p50={:.6} p95={:.6} p99={:.6}",
            self.load,
            p50.as_secs_f64() * 1000.,
            p95.as_secs_f64() * 1000.,
            p99.as_secs_f64() * 1000.
        );
        assert!(
            p50 > Duration::ZERO
                && p50 <= STEP
                && p95 <= STEP
                && p99 <= 2 * STEP,
            "tick budget exceeded: {samples:?}"
        );
    }

    /// Reconciles delivered frames with the meter and checks each peer's edit history.
    fn verify_traffic(&self) {
        for (i, client) in self.clients.iter().enumerate() {
            let mut received = Traffic::default();
            let mut edits = Vec::new();
            let mut acks = 0;
            let mut opened = 0;
            let mut baselines = 0;
            let anchor = ChunkPos::from_world(self.load.origin(i)).0;
            let retained: HashSet<_> =
                ChunkPlanner::area(anchor, 2.5).collect();
            assert!(client.io.is_connected());
            for event in &client.inbox {
                match event {
                    ClientEvent::Control(msg) => {
                        received.control_bytes +=
                            encode_frame(msg).expect("control").len();
                        match msg {
                            ControlS2C::Reject { .. }
                            | ControlS2C::PlayerLeft { .. }
                            | ControlS2C::ContainerClosed { .. } => {
                                panic!("{msg:?}")
                            },
                            ControlS2C::BlockActionAck { accepted, cell } => {
                                assert!(
                                    accepted,
                                    "player{i} rejected {cell:?} at ack {acks}"
                                );
                                acks += 1;
                            },
                            ControlS2C::ContainerOpened { cell, .. } => {
                                assert_eq!(*cell, CHEST.to_array());
                                opened += 1;
                            },
                            // Every evicted column must lie outside the original footprint.
                            ControlS2C::UnloadColumns { keys, .. } => {
                                assert!(keys.iter().all(|&[x, z]| {
                                    !retained.contains(&ChunkPos(IVec3::new(
                                        x, 0, z,
                                    )))
                                }));
                            },
                            _ => {},
                        }
                    },
                    ClientEvent::SharedColumn { .. } => {
                        panic!("metered link bypassed the codec")
                    },
                    ClientEvent::Stream(msg) => {
                        received.stream_bytes +=
                            encode_frame(msg).expect("bulk").len();
                        if let StreamS2C::Column(packet) = msg {
                            let column = packet
                                .decode(u16::MAX)
                                .expect("valid exploration column");
                            let [x, z] = column.key;
                            for (y, _) in (column.start..).zip(column.layers) {
                                assert!(
                                    !retained.contains(&ChunkPos(IVec3::new(
                                        x, y, z
                                    )))
                                );
                                baselines += 1;
                            }
                        }
                        if let StreamS2C::ChunkSnapshot(s) = msg {
                            assert!(
                                !retained.contains(&ChunkPos(
                                    IVec3::from_array(s.pos)
                                ))
                            );
                            baselines += 1;
                        }
                        if let StreamS2C::ChunkDelta(delta) = msg {
                            edits.extend(
                                delta
                                    .edits
                                    .iter()
                                    .copied()
                                    .map(|edit| (delta.pos, edit)),
                            );
                        }
                    },
                    ClientEvent::Datagram(msg) => {
                        received.datagram_bytes +=
                            encode_frame(msg).expect("datagram").len()
                    },
                    ClientEvent::Disconnected(reason) => {
                        panic!("player{i} disconnected: {reason}")
                    },
                }
            }
            // QUIC rates use complete delivered application frames, excluding transport overhead.
            if let Some(meter) = &self.sent {
                assert_eq!(
                    meter.lock().expect("meter").get(i),
                    Some(&received)
                );
            } else {
                let ticks: HashSet<_> = client
                    .inbox
                    .iter()
                    .filter_map(|event| match event {
                        ClientEvent::Datagram(DatagramS2C::WorldSnapshot {
                            server_tick,
                            ..
                        }) => Some(server_tick.0),
                        _ => None,
                    })
                    .collect();
                // Roster sends yield to pending reliable controls and datagrams may be lost.
                println!("player{i} roster ticks={}/{TICKS}", ticks.len());
                assert!(
                    ((TICKS as usize * 4).div_ceil(5)..=TICKS as usize)
                        .contains(&ticks.len()),
                    "missing roster updates"
                );
            }
            assert!(received.datagram_bytes > 0);
            let [control, stream, datagram] = [
                received.control_bytes,
                received.stream_bytes,
                received.datagram_bytes,
            ]
            .map(|v| v as f64 / ((TICKS * STEP).as_secs_f64() * 1000.));
            println!(
                "{:?} player{i} KB/s control={control:.4} stream={stream:.4} datagram={datagram:.4}",
                self.load
            );
            let chunks = &self.app.world().resource::<ChunkMap>().0;
            assert!(retained.iter().all(|p| chunks.contains_key(p)));
            if self.load == Load::Explore {
                assert!(
                    baselines > 0,
                    "explorer {i} never streamed new terrain"
                );
            }
            if self.load != Load::Explore {
                assert_eq!((acks, opened), (6, 1));
                for builder in 0..self.clients.len() {
                    for distance in [2, 3] {
                        let cell = self.load.edit_cell(builder, distance);
                        let (pos, local) = ChunkPos::from_world(cell);
                        let history: Vec<_> = edits
                            .iter()
                            .filter(|(p, (idx, _))| {
                                *p == pos.0.to_array()
                                    && usize::from(*idx) == local.index()
                            })
                            .map(|(_, (_, state))| *state)
                            .collect();
                        assert_eq!(
                            history,
                            [self.dirt, BlockId::AIR]
                                .map(voxel_chunk::CellEdit::Set)
                        );
                    }
                }
            }
        }
    }

    /// Checks the final input pipeline, all player inventories/cursors and the authoritative chest.
    fn verify_players(&mut self, expected: InputSeq) {
        let world = self.app.world_mut();
        let coal = world
            .resource::<voxel_assets::Items>()
            .0
            .by_name(&"horizon:coal".parse().expect("name"))
            .expect("coal");
        let mut online = 0;
        for player in world.query::<&ServerPlayer>().iter(world) {
            assert_eq!(
                player.last_acked_seq,
                expected,
                "player {}",
                player.id.as_str()
            );
            let i = player
                .id
                .as_str()
                .strip_prefix("player")
                .expect("fixture ID")
                .parse()
                .expect("index");
            if self.load == Load::Explore {
                assert!(
                    player.motion.position.x
                        > self.load.origin(i).x as f32 + 4.
                );
            }
            if self.load != Load::Explore {
                assert!(
                    (player.motion.position.x
                        - (self.load.origin(i).x as f32 + 0.5))
                        .abs()
                        > 0.01
                );
                assert_eq!(player.carried, None);
                assert!(
                    player
                        .inventory
                        .as_ref()
                        .iter()
                        .flatten()
                        .all(|s| s.item != coal)
                );
            }
            online += 1;
        }
        assert_eq!(online, self.clients.len());
        if self.load != Load::Explore {
            assert!(
                world
                    .query::<&voxel_world::DroppedItem>()
                    .iter(world)
                    .all(|drop| drop.stack().item != coal),
                "chest coal leaked into dropped items"
            );
            world
                .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                    let id = terrain.open_chest(CHEST).expect("live chest");
                    let stacks: Vec<_> = terrain
                        .chest(id)
                        .expect("slots")
                        .as_ref()
                        .iter()
                        .flatten()
                        .copied()
                        .collect();
                    assert_eq!(
                        stacks,
                        [ItemStack::new(coal, 4 * online as u8)]
                    );
                })
                .expect("inspect chest");
        }
    }
}

/// Eight simultaneous explorers cross chunk boundaries with non-overlapping interest regions.
#[test]
fn dispersed_exploration() {
    StressHarness::new(Load::Explore, 8).run();
}

/// Twelve movers build, mine and deposit into the same chest slot on the same ticks.
#[test]
fn concentrated_building() {
    StressHarness::new(Load::Build, 12).run();
}

/// Exercises the shipped QUIC listener at the configured sixteen-player capacity.
#[test]
fn sixteen_quic_builders() {
    let rules = fixture_rules();
    let fingerprint = digest(&rules);
    let server = QuicServer::bind(loopback()).expect("bind");
    let clients = (0..16)
        .map(|i| {
            Client::hello(
                QuicClient::connect(server.local_addr()).expect("connect"),
                &format!("player{i}"),
                fingerprint,
            )
        })
        .collect();
    let mut harness = StressHarness::with_transport(
        Load::QuicBuild,
        rules,
        ServerTransport::Dedicated(server),
        clients,
        None,
    );
    harness.run();

    // Only window closure reads Quinn. Check the shipped listener after all gameplay
    // assertions so this final update cannot change their measured step count.
    harness.app.world_mut().write_message(AppExit::Success);
    harness.app.update();
    let report = harness
        .app
        .world()
        .resource::<ServerTickMetrics>()
        .last_report()
        .expect("shutdown report");
    assert!(report.network.lost_packets.is_some());
    assert!(report.network.queued > report.columns.requests);
    println!("QUIC close {report}");

    // Keep codec timing outside server tick samples and exclude the edited fixture elevation.
    let world = harness.app.world_mut();
    let mut encode = Duration::ZERO;
    let mut decode = Duration::ZERO;
    let mut bytes = 0;
    let mut count = 0;
    for (pos, data) in world
        .query::<(&voxel_world::ChunkCoord, &voxel_world::ChunkData)>()
        .iter(world)
    {
        if pos.0.0.y == 7 || data.0.uniform().is_some() {
            continue;
        }
        let start = Instant::now();
        let snapshot = ChunkSnapshot::encode(
            ChunkEpoch(1),
            pos.0.0.to_array(),
            0,
            &data.0,
        )
        .expect("encode terrain");
        encode += start.elapsed();
        bytes += snapshot.payload.len();
        let start = Instant::now();
        let decoded = snapshot.decode(u16::MAX).expect("decode terrain");
        decode += start.elapsed();
        assert_eq!(&decoded, data.0.as_ref());
        count += 1;
    }
    assert!(count > 0);
    println!(
        "terrain chunks={count} encode_us={:.6} decode_us={:.6} bytes_avg={:.6}",
        encode.as_secs_f64() * 1e6 / count as f64,
        decode.as_secs_f64() * 1e6 / count as f64,
        bytes as f64 / count as f64
    );
}
