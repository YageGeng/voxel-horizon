//! End-to-end coverage of authoritative sessions over the real pack and wire transports.

mod authority;
// Exercise checkpoint recovery through the same file snapshots as the transport tests.
mod checkpoints;
// Exercise the default geology through the same live transports as ordinary edits.
mod geology;
// Exercise the reporting clock without a renderer or a network driver.
mod metrics;
#[path = "../common/mod.rs"]
mod models;
// Exercise the shared authority against the shipped terrain, including checkpoint recovery.
mod ruins;
mod streaming;
mod stress;
// Isolate opt-in real-time wildlife measurements from ordinary transport assertions.
mod wildlife;
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use voxel_assets::ContentRules;
use voxel_chunk::ChunkPos;
use voxel_net::*;
use voxel_protocol::*;
use voxel_server::{ServerConfig, ServerHandle, ServerTransport};
use voxel_world::VoxelWorld;

impl authority::RecoveryFolder {
    /// Claim an empty scratch directory before attaching the recursive cleanup guard.
    fn private(case: &str) -> Self {
        let path = std::env::temp_dir()
            .join(format!("vh-{case}-{}", std::process::id()));
        std::fs::create_dir(&path).expect("exclusive test directory");
        Self(path)
    }
}

/// A flat regional test arena keeps interaction geometry independent of the shipping seed.
fn fixture_rules() -> ContentRules {
    let mut rules = ContentRules::load_dir(&content()).expect("pack");
    rules.worldgen.0 =
        include_str!("../../../voxel-worldgen/tests/fixtures/flat.json").into();
    rules
}

/// Locates the content used by the game client.
fn content() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content")
}

/// Reserves an OS-assigned loopback port.
fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}

/// Keeps each test world's horizontal generation workload small.
fn config() -> ServerConfig {
    ServerConfig::builder()
        .world_name("Integration".into())
        .seed(0)
        .view_radius(1)
        .build()
}

/// Produces the same fingerprint as the game client.
fn digest(rules: &ContentRules) -> ContentDigest {
    // Mirror live terrain revision checks even in the flat, ruin-free arena.
    voxel_server::session_digest(
        &rules.blocks,
        &rules.items,
        rules.gameplay,
        &rules.worldgen,
    )
}

/// Inspect either delivery path at a particular layer, including its epoch and revision.
fn baseline_at(
    event: &ClientEvent,
    pos: ChunkPos,
) -> Option<(ChunkEpoch, u64, std::sync::Arc<voxel_chunk::Chunk>)> {
    let decoded;
    let (epoch, column) = match event {
        ClientEvent::SharedColumn { epoch, column } => (*epoch, column),
        ClientEvent::Stream(StreamS2C::Column(packet))
            if packet.key == pos.0.xz().to_array() =>
        {
            decoded = packet.decode(u16::MAX).expect("decodable column");
            (packet.epoch, &decoded)
        },
        _ => return None,
    };
    if column.key != pos.0.xz().to_array() {
        return None;
    }
    let (revision, chunk) = column
        .layers
        .get(usize::try_from(pos.0.y - column.start).ok()?)?;
    Some((epoch, *revision, std::sync::Arc::clone(chunk)))
}

struct Client<C> {
    io: C,
    inbox: Vec<ClientEvent>,
}

impl<C: NetClient> Client<C> {
    /// Starts the application handshake on the selected transport.
    fn hello(mut io: C, id: &str, digest: ContentDigest) -> Self {
        io.send_control(ControlC2S::Hello {
            content_digest: digest,
            player_id: PlayerId::new(id).expect("valid ID"),
            display_name: id.into(),
            view_radius: 8,
        })
        .expect("queue hello");
        Self {
            io,
            inbox: Vec::new(),
        }
    }

    /// Advances the optional foreground server and waits for one matching event.
    #[track_caller]
    fn take(
        &mut self,
        mut step: impl FnMut(),
        matches: impl Fn(&ClientEvent) -> bool,
    ) -> ClientEvent {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            step();
            self.io.poll_events(&mut self.inbox);
            if let Some(index) = self.inbox.iter().position(&matches) {
                return self.inbox.remove(index);
            }
            assert!(
                Instant::now() < deadline,
                "missing expected message; {} buffered",
                self.inbox.len()
            );
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// Checks negotiated settings and leaves subsequent events buffered.
    fn welcome(&mut self) {
        self.take(
            || {},
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::Welcome {
                        view_radius: 1,
                        ..
                    })
                )
            },
        );
    }

    /// Requires a roster entry identifying the other peer.
    fn joined(&mut self, id: &str) {
        self.take(|| {}, |e| matches!(e, ClientEvent::Control(ControlS2C::PlayerJoined {player_id,..}) if player_id.as_str()==id));
    }

    /// Requires a real, decodable baseline in the requested feet column.
    fn feet(&mut self, app: &mut App, x: i32) {
        self.take(
            || app.update(),
            |e| baseline_at(e, ChunkPos(IVec3::new(x, 2, 0))).is_some(),
        );
    }
}

/// Two remote players may explore independently and then meet in the same loaded column.
#[test]
fn distant_quic_clients_meet_without_mutual_eviction() {
    let rules = fixture_rules();
    let digest = digest(&rules);
    let server = QuicServer::bind(loopback()).expect("bind");
    let addr = server.local_addr();
    let mut app = config()
        .into_app(rules, ServerTransport::Dedicated(server))
        .expect("start");
    let mut a = Client::hello(
        QuicClient::connect(addr).expect("connect"),
        "alice",
        digest,
    );
    let mut b = Client::hello(
        QuicClient::connect(addr).expect("connect"),
        "bob",
        digest,
    );
    a.feet(&mut app, 0);
    b.feet(&mut app, 0);
    // Move the authoritative anchor so clients never gain a teleport command.
    for x in [320., 0.] {
        let world = app.world_mut();
        let (mut player, mut anchor) = world
            .query::<(&mut voxel_server::ServerPlayer, &mut Transform)>()
            .iter_mut(world)
            .find(|(p, _)| p.id.as_str() == "bob")
            .expect("bob");
        player.motion.position.x = x;
        anchor.translation = player.motion.position;
        b.feet(&mut app, if x == 0. { 0 } else { 10 });
        a.take(|| app.update(), |e| matches!(e, ClientEvent::Datagram(DatagramS2C::WorldSnapshot {players,..}) if players.iter().any(|p| p.player_id.as_str() == "bob" && (p.position[0]-x).abs()<0.01)));
        assert!(!a.inbox.iter().any(|e| matches!(e,ClientEvent::Control(ControlS2C::UnloadColumns{keys,..}) if keys.contains(&[0,0]))));
        // Only snapshots observed after this move can satisfy the next assertion.
        a.inbox.retain(|e| !matches!(e, ClientEvent::Datagram(_)));
    }
    b.take(|| app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::UnloadColumns{keys,..}) if keys.contains(&[10,0])));
    b.io.send_control(ControlC2S::Disconnect {
        reason: "finished".into(),
    })
    .expect("disconnect");
    a.take(|| app.update(), |e| matches!(e,ClientEvent::Control(ControlS2C::PlayerLeft{player_id}) if player_id.as_str()=="bob"));
}

/// Opening the integrated world to LAN keeps the original player's session alive.
#[test]
fn integrated_host_opens_to_lan_and_shuts_down() {
    // Persist a real embedded world so joining the worker proves its final save completed.
    let rules = fixture_rules();
    let digest = digest(&rules);
    let blocks = std::sync::Arc::clone(&rules.blocks.0);
    let dir = std::env::temp_dir()
        .join(format!("voxel-embedded-shutdown-{}", std::process::id()));
    let mut settings = config();
    settings.save = Some(
        voxel_world::WorldSave::create(
            dir.clone(),
            &voxel_world::Level::builder()
                .name("Shutdown".into())
                .seed(0)
                .build(),
            std::sync::Arc::clone(&blocks),
        )
        .expect("create save"),
    );
    let (local, client) = local_pair(64);
    let mut handle = ServerHandle::spawn(
        settings,
        rules,
        ServerTransport::Integrated(ServerMux::new(local)),
    )
    .expect("start");
    assert_eq!(handle.lan_addr(), None);
    let mut a = Client::hello(client, "host", digest);
    a.welcome();
    let addr = handle.open_to_lan(loopback()).expect("open listener");
    assert_eq!(handle.lan_addr(), Some(addr));
    let mut b = Client::hello(
        QuicClient::connect(addr).expect("connect"),
        "guest",
        digest,
    );
    b.welcome();
    a.joined("guest");
    b.joined("host");
    // The owner must see a successful final acknowledgement, not just a joined thread.
    handle.shutdown().expect("successful server shutdown");
    assert_eq!(handle.lan_addr(), None);
    let save = voxel_world::WorldSave::open(dir.clone(), blocks)
        .expect("reopen final checkpoint");
    for name in ["host", "guest"] {
        assert!(
            save.read_player_checkpoint::<serde_json::Value>(
                &PlayerId::new(name).expect("id")
            )
            .expect("player record")
            .is_some()
        );
    }
    drop(save);
    std::fs::remove_dir_all(dir).expect("clean test world");
    a.take(|| {}, |e| matches!(e, ClientEvent::Disconnected(_)));
    b.take(|| {}, |e| matches!(e, ClientEvent::Disconnected(_)));
}

/// Rejected connections never acquire anchors; a committed edit follows a matching baseline.
#[test]
fn rejection_and_revisioned_edit() {
    let rules = fixture_rules();
    let digest = digest(&rules);
    let blocks = &rules.blocks.0;
    let stone =
        blocks.default_state(blocks.block_by_name("stone").expect("stone"));
    let (local, client) = local_pair(32);
    let server = QuicServer::bind(loopback()).expect("bind");
    let addr = server.local_addr();
    let mut mux = ServerMux::new(local);
    mux.attach_quic(server).expect("attach");
    let mut settings = config();
    settings.max_players = 2;
    let mut app = settings
        .into_app(rules, ServerTransport::Integrated(mux))
        .expect("app");
    let mut host = Client::hello(client, "host", digest);
    host.take(
        || app.update(),
        |e| matches!(e, ClientEvent::Control(ControlS2C::Welcome { .. })),
    );
    let mut guest = Client::hello(
        QuicClient::connect(addr).expect("connect"),
        "guest",
        digest,
    );
    guest.take(
        || app.update(),
        |event| {
            matches!(event, ClientEvent::Control(ControlS2C::Welcome { .. }))
        },
    );
    for (id, name, fingerprint, expected) in [
        (
            "host",
            "host",
            ContentDigest([1; 32]),
            RejectReason::ContentMismatch,
        ),
        ("host", "host", digest, RejectReason::DuplicatePlayerId),
        ("third", "third", digest, RejectReason::ServerFull),
        ("third", "   ", digest, RejectReason::InvalidName),
    ] {
        let mut io = QuicClient::connect(addr).expect("connect");
        io.send_control(ControlC2S::Hello {
            content_digest: fingerprint,
            player_id: PlayerId::new(id).expect("valid ID"),
            display_name: name.into(),
            view_radius: 1,
        })
        .expect("send hello");
        let mut rejected = Client {
            io,
            inbox: Vec::new(),
        };
        rejected.take(|| app.update(), |event| {
            matches!(event, ClientEvent::Control(ControlS2C::Reject {reason}) if reason == &expected)
        });
    }
    let cell = IVec3::new(1, 240, 1);
    let (pos, local) = ChunkPos::from_world(cell);
    let matches_baseline =
        |event: &ClientEvent| baseline_at(event, pos).is_some();
    let baselines = [
        host.take(|| app.update(), matches_baseline),
        guest.take(|| app.update(), matches_baseline),
    ];
    host.io.poll_events(&mut host.inbox);
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, stone)
        })
        .expect("edit system")
        .expect("edit block");
    for (index, event) in baselines.into_iter().enumerate() {
        let (epoch, revision, _) =
            baseline_at(&event, pos).expect("matching column");
        let matches_delta = |event: &ClientEvent| {
            let ClientEvent::Stream(StreamS2C::ChunkDelta(delta)) = event
            else {
                return false;
            };
            delta.epoch == epoch
                && delta.pos == pos.0.to_array()
                && delta.base_rev == revision
                && delta.new_rev == revision + 1
                && delta.edits
                    == [(
                        local.index() as u16,
                        voxel_chunk::CellEdit::Set(stone),
                    )]
        };
        if index == 0 {
            host.take(|| app.update(), matches_delta);
        } else {
            guest.take(|| app.update(), matches_delta);
        }
    }
}

/// A one-slot local link must eventually deliver every baseline after the client resumes polling.
#[test]
fn full_queue_retries_without_losing_baselines() {
    use std::collections::HashSet;
    let rules = fixture_rules();
    let fingerprint = digest(&rules);
    let (local, client) = local_pair(1);
    let mut app = config()
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(local)))
        .expect("app");
    let mut host = Client::hello(client, "slow", fingerprint);
    // Leave the Welcome in the only slot while terrain generation and compression finish.
    for _ in 0..30 {
        app.update();
        std::thread::sleep(Duration::from_millis(2));
    }
    host.take(
        || app.update(),
        |e| matches!(e, ClientEvent::Control(ControlS2C::Welcome { .. })),
    );
    let mut column = HashSet::new();
    while column.len() < (ChunkPos::MAX_Y - ChunkPos::MIN_Y) as usize {
        let event = host.take(||app.update(),|e|matches!(e,ClientEvent::SharedColumn{column,..} if column.key==[0,0]));
        if let ClientEvent::SharedColumn { column: data, .. } = event {
            for (y, _) in (data.start..).zip(data.layers) {
                assert!(column.insert(y), "baseline sent twice");
            }
        }
    }
}

/// A player needs all nine sky columns before the renderer can draw the first terrain mesh.
#[test]
fn initial_stream_completes_the_nearby_sky_before_distant_layers() {
    use std::{collections::HashSet, sync::Arc};
    use voxel_block::BlockId;
    use voxel_chunk::{Chunk, SkyScan};
    use voxel_world::{
        ChunkCoord, ChunkData, ChunkEntity, ChunkMap, ChunkRevision,
        StreamingConfig,
    };

    let rules = fixture_rules();
    let fingerprint = digest(&rules);
    let (local, client) = local_pair(256);
    let mut app = config()
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(local)))
        .expect("app");
    // Provide a complete neighborhood and a competing outer column before the first tick.
    let world = app.world_mut();
    world.resource_mut::<StreamingConfig>().max_in_flight = 0;
    for (x, z) in (-1..=1)
        .flat_map(|x| (-1..=1).map(move |z| (x, z)))
        .chain([(2, 0)])
    {
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let pos = ChunkPos(IVec3::new(x, y, z));
            let id = if y < 0 { BlockId(1) } else { BlockId::AIR };
            let entity = world
                .spawn((
                    ChunkEntity,
                    ChunkCoord(pos),
                    ChunkData(Arc::new(Chunk::Uniform(id))),
                    ChunkRevision(u64::from(y.abs_diff(ChunkPos::MIN_Y))),
                ))
                .id();
            world.resource_mut::<ChunkMap>().0.insert(pos, entity);
        }
        // The fixture bypasses workers, so publish the horizontal data alongside its layers.
        let tile = world
            .resource::<voxel_world::Generator>()
            .0
            .biome_tile(ChunkPos(IVec3::new(x, 0, z)))
            .expect("fixture is in bounds");
        world
            .resource_mut::<ChunkMap>()
            .0
            .set_biomes(IVec2::new(x, z), tile);
    }
    let mut host = Client::hello(client, "sky", fingerprint);
    let mut received = HashSet::new();
    // Uniform layers have no asynchronous encoding work. Bound ticks rather than wall time.
    for _ in 0..32 {
        app.update();
        host.io.poll_events(&mut host.inbox);
        for event in host.inbox.drain(..) {
            let ClientEvent::SharedColumn { column, .. } = event else {
                continue;
            };
            let [x, z] = column.key;
            assert!(
                x.abs() <= 1 && z.abs() <= 1,
                "outer column arrived before the local sky"
            );
            for (y, (revision, chunk)) in (column.start..).zip(column.layers) {
                assert!(received.insert([x, y, z]));
                assert_eq!(revision, u64::from(y.abs_diff(ChunkPos::MIN_Y)));
                let expected = if y < 0 { BlockId(1) } else { BlockId::AIR };
                assert_eq!(chunk.uniform(), Some(expected));
            }
            if received.len() == 9 * SkyScan::LAYERS {
                return;
            }
        }
    }
    panic!("received only {} nearby layers", received.len());
}

/// Freeze edits for a background checkpoint, then change them again before the shutdown barrier.
#[test]
fn background_checkpoint_keeps_a_newer_edit_and_skips_generated_layers() {
    use voxel_world::{
        ChunkData, ChunkMap, Level, SaveWorld, StreamingAnchor, Unsaved,
        WorldSave,
    };
    let dir = std::env::temp_dir()
        .join(format!("regional-autosave-{}", std::process::id()));
    let rules =
        ContentRules::load_dir(&content()).expect("load shipped content");
    let blocks = std::sync::Arc::clone(&rules.blocks.0);
    let stone =
        blocks.default_state(blocks.block_by_name("stone").expect("stone"));
    let glass =
        blocks.default_state(blocks.block_by_name("glass").expect("glass"));
    let level = Level::builder().name("save".into()).seed(20261128).build();
    let save =
        WorldSave::create(dir.clone(), &level, std::sync::Arc::clone(&blocks))
            .expect("create save");
    let (server, _peer) = local_pair(256);
    let mut app = ServerConfig::builder()
        .world_name("save".into())
        .view_radius(1)
        .seed(20261128)
        .save(Some(save))
        .build()
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(server)))
        .expect("server");
    let cell = IVec3::new(3, 801, 5);
    let (pos, local) = ChunkPos::from_world(cell);
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        app.update();
        if app.world().resource::<ChunkMap>().0.ready(pos.0.xz()) {
            break;
        }
        assert!(Instant::now() < deadline, "waiting for test column");
        std::thread::yield_now();
    }
    let world = app.world_mut();
    assert_eq!(world.query::<&Unsaved>().iter(world).count(), 0);
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(cell, stone)
        })
        .expect("edit")
        .expect("stone");
    world.trigger(SaveWorld { wait: false });
    world.flush();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(cell, glass)
        })
        .expect("edit")
        .expect("glass");
    while !dir.join("checkpoint.json").exists() {
        assert!(Instant::now() < deadline, "background publication");
        app.update();
        std::thread::yield_now();
    }
    let entity = app.world().resource::<ChunkMap>().0[&pos];
    assert!(app.world().get::<Unsaved>(entity).is_some());
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut().flush();
    drop(app);
    let restored =
        WorldSave::open(dir.clone(), blocks).expect("open latest checkpoint");
    let (server, _remote) = local_pair(32);
    let mut next = ServerConfig::builder()
        .world_name("reopen".into())
        .view_radius(1)
        .seed(20261128)
        .save(Some(restored))
        .build()
        .into_app(
            ContentRules::load_dir(&content()).expect("pack"),
            ServerTransport::Integrated(ServerMux::new(server)),
        )
        .expect("reopen server");
    next.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    loop {
        next.update();
        let w = next.world();
        if let Some(data) = w
            .resource::<ChunkMap>()
            .0
            .get(&pos)
            .and_then(|e| w.get::<ChunkData>(*e))
        {
            assert_eq!(data.0.get(local), glass);
            break;
        }
        assert!(Instant::now() < deadline, "restoring saved layer");
    }
    drop(next);
    std::fs::remove_dir_all(dir).expect("remove temporary save");
}
