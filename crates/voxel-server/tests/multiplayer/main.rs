//! End-to-end coverage of authoritative sessions over the real pack and wire transports.

mod authority;
#[path = "../common/mod.rs"]
mod models;
mod stress;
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
    ContentDigest::from_registry(
        &rules.blocks.0,
        rules.items.0.iter().map(|item| item.name.to_string()),
    )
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
        let event = self.take(|| app.update(),|e| matches!(e, ClientEvent::Stream(StreamS2C::ChunkSnapshot(s)) if s.pos==[x,2,0]));
        if let ClientEvent::Stream(StreamS2C::ChunkSnapshot(snapshot)) = event {
            snapshot.decode(u16::MAX).expect("decodable baseline");
        }
    }
}

/// Two remote players may explore independently and then meet in the same loaded column.
#[test]
fn distant_quic_clients_meet_without_mutual_eviction() {
    let rules = ContentRules::load_dir(&content()).expect("pack");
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
        assert!(!a.inbox.iter().any(|e| matches!(e,ClientEvent::Control(ControlS2C::UnloadChunks{coords,..}) if coords.contains(&[0,2,0]))));
        // Only snapshots observed after this move can satisfy the next assertion.
        a.inbox.retain(|e| !matches!(e, ClientEvent::Datagram(_)));
    }
    b.take(|| app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::UnloadChunks{coords,..}) if coords.contains(&[10,2,0])));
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
    let rules = ContentRules::load_dir(&content()).expect("pack");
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
    handle.shutdown();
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
    let rules = ContentRules::load_dir(&content()).expect("pack");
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
    let matches_baseline = |event: &ClientEvent| matches!(event, ClientEvent::Stream(StreamS2C::ChunkSnapshot(snapshot)) if snapshot.pos == pos.0.to_array());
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
        let ClientEvent::Stream(StreamS2C::ChunkSnapshot(baseline)) = event
        else {
            unreachable!()
        };
        let matches_delta = |event: &ClientEvent| {
            let ClientEvent::Stream(StreamS2C::ChunkDelta(delta)) = event
            else {
                return false;
            };
            delta.epoch == baseline.epoch
                && delta.pos == baseline.pos
                && delta.base_rev == baseline.rev
                && delta.new_rev == baseline.rev + 1
                && delta.edits == [(local.index() as u16, stone.0)]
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
    let rules = ContentRules::load_dir(&content()).expect("pack");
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
        let event = host.take(|| app.update(), |e| matches!(e, ClientEvent::Stream(StreamS2C::ChunkSnapshot(s)) if matches!(s.pos, [0, _, 0])));
        if let ClientEvent::Stream(StreamS2C::ChunkSnapshot(snapshot)) = event {
            assert!(column.insert(snapshot.pos), "baseline sent twice");
        }
    }
}
