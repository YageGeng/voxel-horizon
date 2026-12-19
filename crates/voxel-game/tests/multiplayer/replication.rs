//! Deterministic client-side protocol tests using a real in-process transport.

use super::Client;
use bevy::{prelude::*, time::TimeUpdateStrategy};
use std::time::Duration;
use voxel_block::{BlockId, Face};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_core::{DayTime, WeatherCell, WeatherGrid, WeatherKey};
use voxel_game::net::NetSession;
use voxel_net::{
    ConnectionId, LocalServer, NetServer, ServerEvent, local_pair,
};
use voxel_physics::RayHit;
use voxel_player::{
    LocalIdentity, LocalPlayer, RemoteBlockAction, VisualOffset,
};
use voxel_protocol::*;
use voxel_world::{ChunkData, ChunkMap, Forecast};

struct Replica {
    client: Client,
    server: LocalServer,
}

impl Replica {
    /// Joins an idle server and installs one air chunk for deterministic local movement.
    fn new() -> Self {
        Self::join(Client::new())
    }

    /// Send one baseline so a title join can be observed before its whole sky is available.
    fn join(client: Client) -> Self {
        Self::with_radius(client, 1)
    }

    /// Negotiate a larger ring for tests that must observe real view demand beyond the spawn halo.
    fn with_radius(mut client: Client, view_radius: u8) -> Self {
        let (mut server, endpoint) = local_pair(64);
        client
            .app
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO))
            .insert_resource(
                NetSession::builder().client(Box::new(endpoint)).build(),
            );
        server
            .send_control(
                ConnectionId(0),
                ControlS2C::Welcome {
                    session_id: SessionId(0),
                    world_name: "Test".into(),
                    seed: 4,
                    day_time: 0,
                    advance_time: false,
                    spawn: [8., 8., 8.],
                    view_radius,
                    server_tick: Tick(0),
                    chunk_epoch: ChunkEpoch(1),
                },
            )
            .expect("welcome");
        // The ordered control binds all independent packets to the initial subscription.
        server
            .send_control(
                ConnectionId(0),
                ControlS2C::OpenColumn {
                    epoch: ChunkEpoch(1),
                    key: [0, 0],
                    subscription: 0,
                },
            )
            .expect("open initial terrain subscription");
        server
            .send_stream(
                ConnectionId(0),
                StreamS2C::ChunkSnapshot(
                    ChunkSnapshot::encode(
                        ChunkEpoch(1),
                        [0; 3],
                        1,
                        &Chunk::Uniform(BlockId::AIR),
                    )
                    .expect("baseline"),
                ),
            )
            .expect("chunk");
        client.app.update();
        client.app.update();
        // Async workers may finish on any later frame, including under a loaded CI runner.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !client
            .app
            .world()
            .resource::<ChunkMap>()
            .0
            .contains_key(&ChunkPos(IVec3::ZERO))
        {
            assert!(
                std::time::Instant::now() < deadline,
                "baseline decode timed out"
            );
            client.app.update();
            std::thread::yield_now();
        }
        Self { client, server }
    }

    /// Polls the authoritative end for all messages sent since the last assertion.
    fn events(&mut self) -> Vec<ServerEvent> {
        let mut events = Vec::new();
        self.server.poll_events(&mut events);
        events
    }

    /// Delivers a correction without allowing another fixed tick between send and reconciliation.
    fn correct(&mut self, seq: u32, position: Vec3, velocity: Vec3) {
        let id = self
            .client
            .app
            .world()
            .resource::<LocalIdentity>()
            .0
            .clone();
        let snapshot = PlayerSnapshot::builder()
            .player_id(id)
            .last_acked_seq(InputSeq(seq))
            .position(position.to_array())
            .velocity(velocity.to_array())
            .yaw(0.)
            .pitch(0.)
            .build();
        self.server
            .send_datagram(
                ConnectionId(0),
                DatagramS2C::WorldSnapshot {
                    server_tick: Tick(u64::from(seq)),
                    players: vec![snapshot],
                },
            )
            .expect("snapshot");
        self.client.app.update();
    }

    /// Reads the correction used by the local camera interpolation.
    fn offset(&mut self) -> Vec3 {
        let world = self.client.app.world_mut();
        world
            .query_filtered::<&VisualOffset, With<LocalPlayer>>()
            .single(world)
            .expect("offset")
            .0
    }

    /// Reads the replicated cell touched by this test's terrain messages.
    fn block(&self) -> BlockId {
        let world = self.client.app.world();
        let &entity = world
            .resource::<ChunkMap>()
            .0
            .get(&ChunkPos(IVec3::ZERO))
            .expect("baseline installed");
        world
            .get::<ChunkData>(entity)
            .expect("data")
            .0
            .get(LocalPos::from_index(0).expect("cell"))
    }

    /// Sends an independently revisioned edit to the first cell of the mirrored chunk.
    fn delta(&mut self, base: u64, next: u64, state: u16) {
        let delta = ChunkDelta::builder()
            .epoch(ChunkEpoch(1))
            .pos([0; 3])
            .base_rev(base)
            .new_rev(next)
            .edits(vec![(0, voxel_chunk::CellEdit::Set(BlockId(state)))])
            .build();
        self.server
            .send_stream(ConnectionId(0), StreamS2C::ChunkDelta(delta))
            .expect("delta");
        self.client.app.update();
    }
}

/// A Welcome and a partial column must keep cancellation available until the scene can load.
#[test]
fn partial_spawn_can_be_cancelled_after_welcome() {
    let mut client = Client::new();
    client
        .app
        .insert_resource(voxel_ui::ConnectionStatus::Server(
            ([127, 0, 0, 1], 25565).into(),
        ));
    let mut replica = Replica::join(client);
    replica.client.app.update();
    assert!(!replica.client.playing());
    replica.client.press("title.cancel");
    let world = replica.client.app.world();
    assert!(world.resource::<ChunkMap>().0.is_empty());
    assert!(!world.contains_resource::<voxel_world::RemoteWorld>());
    assert!(!world.contains_resource::<voxel_ui::ConnectionStatus>());
    assert!(!world.contains_resource::<NetSession>());
}

/// Replication keeps the newest issued forecast even when the sky clock is
/// paused. Joining another server must not inherit the previous window.
#[test]
fn weather_follows_the_session_and_rejects_bad_windows() {
    let mut client = Client::new();
    client
        .app
        .insert_resource(voxel_ui::ConnectionStatus::Server(
            ([127, 0, 0, 1], 25565).into(),
        ));
    let mut replica = Replica::join(client);
    assert!(!replica.client.app.world().contains_resource::<Forecast>());
    let key = WeatherKey::at(IVec2::new(-513, 760), 600);
    for (issued, window) in [
        (36, key),
        (35, WeatherKey::at(IVec2::ZERO, 450)),
        (36, WeatherKey::at(IVec2::ZERO, 600)),
        (37, WeatherKey { start: 601, ..key }),
        (
            38,
            WeatherKey {
                center: [i32::MAX, 0],
                ..key
            },
        ),
    ] {
        replica
            .server
            .send_control(
                ConnectionId(0),
                ControlS2C::WeatherSync {
                    server_tick: Tick(issued),
                    grid: Box::new(WeatherGrid::gather(window, |_| {
                        WeatherCell::default()
                    })),
                },
            )
            .expect("forecast");
    }
    replica.client.app.update();
    let current = replica.client.app.world().resource::<Forecast>();
    assert_eq!(current.issued, 36);
    assert_eq!(current.grid.key, key);
    replica.client.press("title.cancel");
    assert!(!replica.client.app.world().contains_resource::<Forecast>());
}

/// A small offset survives deterministic replay, and a distant correction clears it.
#[test]
fn corrections_replay_the_unacknowledged_suffix() {
    let mut replica = Replica::new();
    replica.client.walk(Vec2::new(0.601, 0.), 0.5);
    let world = replica.client.app.world_mut();
    world.run_schedule(FixedUpdate);
    let first = replica.client.feet();
    let world = replica.client.app.world_mut();
    let velocity = world
        .query_filtered::<&voxel_player::Velocity, With<LocalPlayer>>()
        .single(world)
        .expect("velocity")
        .0;
    for _ in 0..3 {
        world.run_schedule(FixedUpdate);
    }
    let last = replica.client.feet();
    replica.correct(1, first + Vec3::X, velocity);
    assert!(replica.client.feet().distance(last + Vec3::X) < 0.0001);
    assert!(replica.offset().distance(-Vec3::X) < 0.0001);
    replica.correct(4, last + 8. * Vec3::X, Vec3::ZERO);
    assert!(replica.client.feet().distance(last + 8. * Vec3::X) < 0.0001);
    assert_eq!(replica.offset(), Vec3::ZERO);
}

/// Reliable controls preserve the mirror until a matching revision arrives and gaps request one baseline.
#[test]
fn actions_wait_for_server_deltas_and_resync_gaps() {
    let mut replica = Replica::new();
    let world = replica.client.app.world_mut();
    let cell = IVec3::ZERO;
    let state = BlockId(1);
    for action in [
        RemoteBlockAction::PlaceBlock {
            hit: RayHit {
                cell,
                face: Face::Up,
                point: Vec3::Y,
            },
            direction: Vec3::NEG_Y,
            state,
            sneaking: true,
        },
        RemoteBlockAction::StartMining {
            cell,
            expected: state,
            slot: 2,
        },
        RemoteBlockAction::CancelMining,
        RemoteBlockAction::StartMining {
            cell,
            expected: state,
            slot: 2,
        },
        RemoteBlockAction::FinishMining {
            cell,
            expected: state,
        },
    ] {
        world.write_message(action);
    }
    replica.client.app.update();
    let controls: Vec<_> = replica
        .events()
        .into_iter()
        .filter_map(|event| match event {
            ServerEvent::Control { message, .. } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(
        controls,
        [
            ControlC2S::PlaceBlock {
                target_cell: [0; 3],
                face: Face::Up.index() as u8,
                hit_point: [0., 1., 0.],
                look_dir: [0., -1., 0.],
                block_state: 1,
                sneaking: true
            },
            ControlC2S::StartMining {
                cell: [0; 3],
                expected_state: 1,
                tool_slot: 2
            },
            ControlC2S::CancelMining,
            ControlC2S::StartMining {
                cell: [0; 3],
                expected_state: 1,
                tool_slot: 2
            },
            ControlC2S::FinishMining {
                cell: [0; 3],
                expected_state: 1
            },
        ]
    );
    assert_eq!(replica.block(), BlockId::AIR);
    replica.delta(1, 2, 1);
    assert_eq!(replica.block(), state);
    // The missing predecessor can still arrive before the server's repair.
    replica.delta(3, 4, 1);
    assert_eq!(replica.block(), state);
    assert_eq!(
        replica.events(),
        [ServerEvent::Control {
            conn: ConnectionId(0),
            message: ControlC2S::RequestChunkResync {
                epoch: ChunkEpoch(1),
                pos: [0; 3]
            }
        }]
    );
    replica.delta(2, 3, 0);
    assert_eq!(replica.block(), state);
    replica.delta(4, 5, 0);
    // A late duplicate is already covered and must not trigger another resync.
    replica.delta(3, 4, 1);
    assert_eq!(replica.block(), BlockId::AIR);
    assert!(replica.events().is_empty());
    replica
        .server
        .send_control(
            ConnectionId(0),
            ControlS2C::DayTimeSync {
                ticks: 999,
                advance: true,
            },
        )
        .expect("clock");
    replica.client.app.update();
    let clock = replica.client.app.world().resource::<DayTime>();
    assert_eq!(clock.ticks, 999);
    assert!(clock.advance);
}

/// Natural overflow can advance twice while a shared or compressed column still awaits installation.
#[test]
fn water_deltas_overtaking_the_baseline_replay_in_revision_order() {
    let mut replica = Replica::new();
    let conn = ConnectionId(0);
    let epoch = ChunkEpoch(1);
    let registry = &replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0;
    let source =
        registry.default_state(registry.block_by_name("water").unwrap());
    let stream = registry.with_property(source, "level", "1").unwrap();
    // Both layers use the live (0, 0) subscription but have no installed base yet.
    for y in [1, 2] {
        let pos = ChunkPos(IVec3::Y * y);
        let column = ColumnData::builder()
            .key([0, 0])
            .start(y)
            .layers(vec![(
                5,
                std::sync::Arc::new(Chunk::Uniform(BlockId::AIR)),
            )])
            .build();
        let mut changes = [(5, stream), (6, source)];
        if y == 1 {
            // Even the ordered local transport defers installation until after the event loop.
            replica
                .server
                .send_shared_column(conn, epoch, column.clone())
                .unwrap();
        } else {
            // Independent streams need not preserve the server's edit order.
            changes.reverse();
        }
        for (base, state) in changes {
            let delta = ChunkDelta::builder()
                .epoch(epoch)
                .pos(pos.0.to_array())
                .base_rev(base)
                .new_rev(base + 1)
                .edits(vec![(0, voxel_chunk::CellEdit::Set(state))])
                .build();
            replica
                .server
                .send_stream(conn, StreamS2C::ChunkDelta(delta))
                .unwrap();
        }
        if y == 2 {
            // A QUIC stream may beat even the first byte of its compressed baseline.
            replica.client.app.update();
            for packet in column.encode(epoch).unwrap() {
                replica.server.send_stream(conn, packet).unwrap();
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            replica.client.app.update();
            let world = replica.client.app.world();
            if let Some(&entity) = world.resource::<ChunkMap>().0.get(&pos) {
                // The first visible frame must already contain the source, without a repair response.
                assert_eq!(
                    world.get::<voxel_world::ChunkRevision>(entity).unwrap().0,
                    7
                );
                assert_eq!(
                    world
                        .get::<ChunkData>(entity)
                        .unwrap()
                        .0
                        .get(LocalPos::default()),
                    source
                );
                break;
            }
            assert!(std::time::Instant::now() < deadline, "missing {pos:?}");
            std::thread::yield_now();
        }
    }
    assert!(!replica.events().iter().any(|event| matches!(
        event,
        ServerEvent::Control {
            message: ControlC2S::RequestChunkResync { .. },
            ..
        }
    )));
}

/// The publisher repeats a bounded ordered suffix and retains wire precision for analog controls.
#[test]
fn input_batches_repeat_quantized_fixed_steps() {
    let mut replica = Replica::new();
    replica.client.walk(Vec2::new(0.601, -0.23), 0.5);
    replica
        .client
        .app
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(50),
        ));
    let mut previous = None;
    for _ in 0..4 {
        replica.client.app.update();
        let frames = replica
            .events()
            .into_iter()
            .find_map(|event| match event {
                ServerEvent::Datagram {
                    message: DatagramC2S::InputBatch { frames },
                    ..
                } => Some(frames),
                _ => None,
            })
            .expect("input batch");
        assert!(
            frames
                .windows(2)
                .all(|pair| matches!(pair, [a,b] if b.seq.0 == a.seq.0 + 1))
        );
        assert!(frames.iter().all(|frame| frame.wish == [76, -29]));
        if let Some(seq) = previous {
            assert!(frames.iter().any(|frame| frame.seq == seq));
        }
        previous = frames.last().map(|frame| frame.seq);
        assert!(frames.len() <= MAX_INPUT_BATCH_FRAMES);
        if previous.is_some_and(|seq| seq.0 >= 8) {
            assert_eq!(frames.len(), 8);
        }
    }
}

/// An unload in the same poll cancels even a completed but uninstalled decode.
#[test]
fn unload_cancels_pending_baseline() {
    let mut replica = Replica::new();
    let pos = [0; 3];
    let baseline = ChunkSnapshot::encode(
        ChunkEpoch(1),
        pos,
        2,
        &Chunk::Uniform(BlockId(1)),
    )
    .expect("baseline");
    replica
        .server
        .send_stream(ConnectionId(0), StreamS2C::ChunkSnapshot(baseline))
        .expect("snapshot");
    replica
        .server
        .send_control(
            ConnectionId(0),
            ControlS2C::UnloadColumns {
                epoch: ChunkEpoch(1),
                keys: vec![[pos[0], pos[2]]],
            },
        )
        .expect("unload");
    for _ in 0..8 {
        replica.client.app.update();
        assert!(
            replica
                .client
                .app
                .world()
                .resource::<ChunkMap>()
                .0
                .is_empty()
        );
    }
}

/// A newer per-drop pose survives datagram reordering, while reliable stack changes preserve its location.
#[test]
fn ordered_stack_changes_and_reordered_poses() {
    use voxel_world::DroppedItem;
    let mut replica = Replica::new();
    let item = replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .iter()
        .find(|d| d.item.max_stack_size() >= 3)
        .expect("stackable")
        .item;
    let stack = WireItemStack::from(voxel_inventory::ItemStack::new(item, 3));
    let conn = ConnectionId(0);
    let id = NetEntityId(17);
    replica
        .server
        .send_control(
            conn,
            ControlS2C::DropSpawned {
                server_tick: Tick(0),
                id,
                stack,
                position: [8.; 3],
                velocity: [0.; 3],
            },
        )
        .expect("spawn");
    for (tick, position) in [(19, [9.; 3]), (18, [8.; 3])] {
        replica
            .server
            .send_datagram(
                conn,
                DatagramS2C::DropsSnapshot {
                    server_tick: Tick(tick),
                    drops: vec![
                        DropPose::builder()
                            .id(id)
                            .position(position)
                            .velocity([0.; 3])
                            .build(),
                    ],
                },
            )
            .expect("pose");
    }
    replica
        .server
        .send_control(
            conn,
            ControlS2C::DropUpdated {
                id,
                stack: WireItemStack { count: 2, ..stack },
            },
        )
        .expect("partial pickup");
    replica.client.app.update();
    let world = replica.client.app.world_mut();
    let drop = world
        .query::<&DroppedItem>()
        .single(world)
        .expect("one mirror");
    assert_eq!(drop.stack().count, 2);
    assert_eq!(drop.position(), Vec3::splat(9.));
    assert!(drop.at_rest());
    replica
        .server
        .send_control(conn, ControlS2C::DropDespawned { id })
        .expect("despawn");
    replica.client.app.update();
    let world = replica.client.app.world_mut();
    assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 0);
}

/// Corrupt or overlapping chunks must terminate the transfer before publishing a cache file.
#[test]
fn invalid_model_transfers_never_publish() {
    let hash = PackHash(*blake3::hash(b"1234").as_bytes());
    for (first, second, reason) in [
        ((2, 4, b"34"), (0, 4, b"xx"), "YSM archive digest mismatch"),
        ((1, 4, b"23"), (2, 4, b"34"), "overlapping YSM chunks"),
        ((2, 4, b"34"), (0, 5, b"12"), "invalid YSM chunk length"),
    ] {
        let mut replica = Replica::new();
        let wearer = replica
            .client
            .app
            .world()
            .resource::<LocalIdentity>()
            .0
            .clone();
        for control in [
            ControlS2C::YsmCatalog {
                packs: vec![
                    YsmPackEntry::builder()
                        .model_id("visitor.zip".into())
                        .pack_hash(hash)
                        .byte_len(4)
                        .textures(vec![])
                        .build(),
                ],
            },
            ControlS2C::PlayerAppearanceUpdated {
                player_id: wearer,
                appearance: PlayerAppearanceWire::builder()
                    .model("visitor.zip".into())
                    .texture(String::new())
                    .build(),
            },
        ] {
            replica
                .server
                .send_control(ConnectionId(0), control)
                .expect("catalog");
        }
        // A missing file is discovered by the cache worker on a later frame.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            replica.client.app.update();
            if replica.events().iter().any(|event| {
                matches!(event, ServerEvent::Control {
                message: ControlC2S::RequestYsmPack { pack_hash }, ..
            } if *pack_hash == hash)
            }) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "missing pack was never requested"
            );
            std::thread::yield_now();
        }
        for (offset, total_len, data) in [first, second] {
            replica
                .server
                .send_stream(
                    ConnectionId(0),
                    StreamS2C::YsmPackChunk {
                        pack_hash: hash,
                        offset,
                        total_len,
                        data: data.to_vec(),
                    },
                )
                .expect("stream");
            replica.client.app.update();
        }
        // Digest failures are reported when the completed transfer worker is polled.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while replica
            .client
            .app
            .world()
            .resource::<voxel_ui::MultiplayerMenu>()
            .notice
            .is_none()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "transfer error was never reported"
            );
            replica.client.app.update();
            std::thread::yield_now();
        }
        assert_eq!(
            replica
                .client
                .app
                .world()
                .resource::<voxel_ui::MultiplayerMenu>()
                .notice
                .as_deref(),
            Some(reason)
        );
        assert!(!replica.client.dir.join("ysm_cache").exists());
    }
}

/// Ordered public frames equip both remote hands and start only that body's presentation clocks.
#[test]
fn public_frames_drive_remote_player_components() {
    use voxel_player::{HandSwing, Inventory, PlayerIdentity};
    let mut replica = Replica::new();
    let item = replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .iter()
        .next()
        .expect("item")
        .item;
    let stack = voxel_inventory::ItemStack::new(item, 1);
    let id = PlayerId::new("visitor").expect("id");
    for control in [
        ControlS2C::YsmCatalog { packs: vec![] },
        ControlS2C::PlayerJoined {
            player_id: id.clone(),
            display_name: "Visitor".into(),
            position: [0.; 3],
            yaw: 0.,
            pitch: 0.,
        },
        ControlS2C::PlayerAppearanceUpdated {
            player_id: id.clone(),
            appearance: PlayerAppearanceWire {
                config_values: vec![("v.size".into(), ConfigValueWire::Int(2))],
                ..default()
            },
        },
        ControlS2C::PlayerActionUpdated {
            player_id: id.clone(),
            action: RemoteActionState::builder()
                .main_hand(Some(stack.into()))
                .off_hand(Some(stack.into()))
                .swing_tick(Some(Tick(0)))
                .extra_anim(Some(("wave".into(), Tick(0), true)))
                .build(),
        },
    ] {
        replica
            .server
            .send_control(ConnectionId(0), control)
            .expect("send");
    }
    replica.client.app.update();
    let world = replica.client.app.world_mut();
    let entity = world
        .query::<(Entity, &PlayerIdentity)>()
        .iter(world)
        .find(|(_, p)| p.0 == id)
        .expect("visitor")
        .0;
    let inventory = world.get::<Inventory>(entity).expect("inventory");
    assert_eq!(
        (inventory.stack(0), inventory.stack(Inventory::OFFHAND)),
        (Some(stack), Some(stack))
    );
    assert_eq!(
        world
            .get::<HandSwing>(entity)
            .expect("swing")
            .phase(world.resource::<Time<Virtual>>().elapsed()),
        Some(0.)
    );
    assert_eq!(
        world
            .get::<voxel_avatar::AvatarConfigValues>(entity)
            .expect("config")
            .1,
        [("v.size".into(), 2.)]
    );
    assert_eq!(
        world
            .get::<voxel_avatar::RemoteAvatarClip>(entity)
            .expect("clip")
            .name
            .as_deref(),
        Some("wave")
    );
    assert_eq!(
        world.get::<voxel_avatar::ExtraLock>(entity),
        Some(&voxel_avatar::ExtraLock(true))
    );
}

/// A delayed snapshot and edit must not outrank the fresh revision on a return trip.
#[test]
fn reopened_column_rejects_old_streams_and_accepts_early_new_frames() {
    let mut replica = Replica::new();
    let epoch = ChunkEpoch(1);
    let conn = ConnectionId(0);
    replica
        .server
        .send_control(
            conn,
            ControlS2C::UnloadColumns {
                epoch,
                keys: vec![[0, 0]],
            },
        )
        .unwrap();
    replica.client.app.update();
    let column = |subscription, rev, id| {
        ColumnData::builder()
            .key([0, 0])
            .start(0)
            .layers(vec![(rev, std::sync::Arc::new(Chunk::Uniform(id)))])
            .build()
            .encode_for(epoch, subscription)
            .unwrap()
            .remove(0)
    };
    replica
        .server
        .send_stream(conn, column(0, 7, BlockId(1)))
        .unwrap();
    replica
        .server
        .send_stream(conn, column(1, 0, BlockId::AIR))
        .unwrap();
    replica.client.app.update();
    assert!(
        replica
            .client
            .app
            .world()
            .resource::<ChunkMap>()
            .0
            .is_empty()
    );
    replica
        .server
        .send_control(
            conn,
            ControlS2C::OpenColumn {
                epoch,
                key: [0, 0],
                subscription: 1,
            },
        )
        .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(3);
    while replica
        .client
        .app
        .world()
        .resource::<ChunkMap>()
        .0
        .is_empty()
    {
        assert!(std::time::Instant::now() < until);
        replica.client.app.update();
    }
    replica.delta(0, 1, 1);
    assert_eq!(replica.block(), BlockId::AIR);
    replica
        .server
        .send_stream(conn, column(0, 9, BlockId(1)))
        .unwrap();
    for _ in 0..8 {
        replica.client.app.update();
    }
    assert_eq!(replica.block(), BlockId::AIR);
}

/// A 128 Hz client should render steady flight between the server's 30 Hz snapshots,
/// even when one datagram is lost and the stack count changes during the flight.
#[test]
fn drop_playback_keeps_authority_and_renders_between_packets() {
    use voxel_world::DroppedItem;

    let mut replica = Replica::join(Client::configured(|app| {
        app.add_plugins(voxel_scene::DroppedItemPlugin);
    }));
    let app = &mut replica.client.app;
    let item = app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .iter()
        .find(|def| def.item.max_stack_size() >= 2)
        .unwrap()
        .item;
    let stack = WireItemStack::from(voxel_inventory::ItemStack::new(item, 2));
    let id = NetEntityId(91);
    let conn = ConnectionId(0);
    let velocity = [4., 0., 0.];
    replica
        .server
        .send_control(
            conn,
            ControlS2C::DropSpawned {
                server_tick: Tick(0),
                id,
                stack,
                position: [4., 8., 4.],
                velocity,
            },
        )
        .unwrap();
    app.update();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1. / 128.),
    ));
    let mut server_x = 4.;
    let mut frames = Vec::new();
    for frame in 1..=96 {
        // Deliver each 30 Hz boundary on its first available render frame, except one lost packet.
        let tick = frame * u64::from(voxel_core::DayTime::TPS) / 128;
        if tick != (frame - 1) * u64::from(voxel_core::DayTime::TPS) / 128
            && tick != 12
        {
            server_x = 4. + 4. * tick as f32 / voxel_core::DayTime::TPS as f32;
            let pose = DropPose::builder()
                .id(id)
                .position([server_x, 8., 4.])
                .velocity(velocity)
                .build();
            replica
                .server
                .send_datagram(
                    conn,
                    DatagramS2C::DropsSnapshot {
                        server_tick: Tick(tick),
                        drops: vec![pose],
                    },
                )
                .unwrap();
        }
        if frame == 40 {
            replica
                .server
                .send_control(
                    conn,
                    ControlS2C::DropUpdated {
                        id,
                        stack: WireItemStack { count: 1, ..stack },
                    },
                )
                .unwrap();
        }
        app.update();
        let world = app.world_mut();
        let (drop, transform) = world
            .query::<(&DroppedItem, &Transform)>()
            .single(world)
            .unwrap();
        assert_eq!(drop.position().x, server_x);
        assert_eq!(drop.stack().count, if frame < 40 { 2 } else { 1 });
        assert!((transform.scale.x - DroppedItem::SIZE).abs() < 1e-5);
        // Include the launch frame so buffering cannot introduce a visible stall.
        frames.push(transform.translation.x);
    }
    assert!(frames[0] > 4.);
    let steps = frames.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
    let frozen = steps.iter().filter(|&&dx| dx.abs() < 1e-5).count();
    let largest = steps.iter().copied().fold(0., f32::max);
    assert!(
        steps.iter().all(|&dx| (0.015..0.05).contains(&dx)) &&
        // Once primed, the steady 4 blocks/s stream should advance exactly 1/32 per frame.
        // The half-speed launch builds a two-tick delay in four server ticks.
        steps[(4 * 128usize).div_ceil(voxel_core::DayTime::TPS as usize)..].iter().all(|&dx| (dx - 1. / 32.).abs() < 1e-5),
        "{frozen}/{} stationary frames, largest step {largest} blocks",
        steps.len()
    );
}

/// Near-column unloads cannot erase a far silhouette, but its epoch and connection can.
#[test]
fn landmark_replacements_obey_session_epoch_and_reconnect_cleanup() {
    use voxel_chunk::{LandmarkCell, LandmarkMask};
    use voxel_world::Landmarks;
    let mut client = Client::new();
    client
        .app
        .insert_resource(voxel_ui::ConnectionStatus::Server(
            ([127, 0, 0, 1], 25565).into(),
        ));
    let mut replica = Replica::join(client);
    let registry = &replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0;
    let lamp = registry.default_state(registry.block_by_name("lamp").unwrap());
    let mask = LandmarkMask {
        bits: 1,
        state: lamp,
    };
    let cell = LandmarkCell {
        index: 0,
        solids: mask,
        lights: mask,
    };
    // These payloads all have valid wire shapes. The negotiated registry
    // alone knows which states can form a wall and which can emit light.
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    assert!(LandmarkCell::valid_for(registry, &[cell]));
    for (solid, light) in [
        (water, lamp),
        (stone, stone),
        (stone, voxel_block::BlockId(u16::MAX)),
    ] {
        let bad = LandmarkCell {
            index: 0,
            solids: LandmarkMask {
                state: solid,
                ..mask
            },
            lights: LandmarkMask {
                state: light,
                ..mask
            },
        };
        assert!(LandmarkCell::valid_slice(&[bad]));
        assert!(!LandmarkCell::valid_for(registry, &[bad]));
    }
    let pos = ChunkPos(IVec3::new(-11, 7, 4));
    let send = |replica: &mut Replica, epoch, cells| {
        replica
            .server
            .send_control(
                ConnectionId(0),
                ControlS2C::Landmark {
                    epoch: ChunkEpoch(epoch),
                    pos: pos.0.to_array(),
                    cells,
                },
            )
            .unwrap();
        replica.client.app.update();
    };
    send(&mut replica, 1, vec![cell]);
    send(&mut replica, 0, Vec::new());
    assert_eq!(
        replica.client.app.world().resource::<Landmarks>().chunks()[&pos]
            .cells
            .as_ref(),
        &[cell]
    );
    send(&mut replica, 1, Vec::new());
    assert!(
        replica
            .client
            .app
            .world()
            .resource::<Landmarks>()
            .chunks()
            .is_empty()
    );
    send(&mut replica, 1, vec![cell]);
    replica.client.press("title.cancel");
    assert!(
        replica
            .client
            .app
            .world()
            .resource::<Landmarks>()
            .chunks()
            .is_empty()
    );
    let fresh = Replica::join(replica.client);
    assert!(
        fresh
            .client
            .app
            .world()
            .resource::<Landmarks>()
            .chunks()
            .is_empty()
    );
}

impl Replica {
    /// Deliver a reliable event without running the next client poll yet.
    fn receipt(&mut self, tick: u64, entries: Vec<PickupLine>) {
        self.server
            .send_control(
                ConnectionId(0),
                ControlS2C::PickupReceipt {
                    server_tick: Tick(tick),
                    entries,
                },
            )
            .expect("structurally valid receipt");
    }

    /// Drain exactly the display messages available without a renderer or icon registry.
    fn pickups(&mut self) -> Vec<voxel_player::Pickup> {
        self.client
            .app
            .world_mut()
            .resource_mut::<Messages<voxel_player::Pickup>>()
            .drain()
            .collect()
    }
}

/// Snapshots can overwrite inventory but cannot swallow receipts, even behind faster datagrams.
#[test]
fn pickup_delivery_uses_its_own_tick_and_never_changes_inventory() {
    let mut replica = Replica::new();
    let item = replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .by_name(&"horizon:oak_wood".parse().unwrap())
        .unwrap();
    replica.correct(100, Vec3::splat(8.), Vec3::ZERO);
    for (tick, count) in [(3, 256), (3, 1), (2, 2), (4, 7)] {
        replica
            .server
            .send_control(
                ConnectionId(0),
                ControlS2C::InventorySync {
                    hotbar: 0,
                    slots: vec![(
                        0,
                        voxel_inventory::ItemStack::new(item, tick as u8)
                            .into(),
                    )],
                    carried: None,
                },
            )
            .unwrap();
        replica.receipt(
            tick,
            vec![PickupLine {
                item: item.id(),
                count,
                durability: None,
            }],
        );
    }
    replica.client.app.update();
    assert_eq!(
        replica
            .pickups()
            .iter()
            .map(|p| p.count)
            .collect::<Vec<_>>(),
        [256, 7]
    );
    let world = replica.client.app.world_mut();
    let bag = world
        .query_filtered::<&voxel_player::Inventory, With<LocalPlayer>>()
        .single(world)
        .unwrap();
    assert_eq!(bag.stack(0), Some(voxel_inventory::ItemStack::new(item, 4)));
    assert_eq!(bag.stack(1), None);
}

/// Slot counts and damage semantics depend on the negotiated registry, not just the wire schema.
#[test]
fn pickup_invalid_components_reject_whole_receipt() {
    for case in 0..5 {
        let mut replica = Replica::new();
        let items = &replica
            .client
            .app
            .world()
            .resource::<voxel_assets::Items>()
            .0;
        let [tool, log, coal] =
            ["iron_pickaxe", "oak_log", "coal"].map(|name| {
                items
                    .by_name(&format!("horizon:{name}").parse().unwrap())
                    .unwrap()
            });
        let (item, durability, count) = match case {
            0 => (tool.id(), None, 1),
            1 => (tool.id(), tool.max_damage(), 1),
            2 => (log.id(), Some(0), 1),
            3 => (u16::MAX, None, 1),
            _ => (tool.id(), Some(0), 36),
        };
        replica.receipt(
            1,
            vec![
                PickupLine {
                    item: coal.id(),
                    count: 1,
                    durability: None,
                },
                PickupLine {
                    item,
                    count,
                    durability,
                },
            ],
        );
        replica.client.app.update();
        assert!(replica.pickups().is_empty());
        assert!(
            replica
                .client
                .app
                .world()
                .resource::<voxel_ui::MultiplayerMenu>()
                .notice
                .as_deref()
                .is_some_and(
                    |reason| reason.contains("invalid replicated stack")
                )
        );
    }
}

/// A partial join has no player yet. Retain only recent keys and reset the watermark on cancel.
#[test]
fn pickup_loading_queue_is_bounded_expires_and_resets() {
    let mut client = Client::new();
    client
        .app
        .insert_resource(voxel_ui::ConnectionStatus::Server(
            ([127, 0, 0, 1], 25565).into(),
        ));
    let mut replica = Replica::join(client);
    let tool = replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .by_name(&"horizon:iron_pickaxe".parse().unwrap())
        .unwrap();
    let line = |damage| PickupLine {
        item: tool.id(),
        durability: Some(damage),
        count: 1,
    };
    // Reuse the same key later so an expired entry cannot be masked by size eviction.
    replica.receipt(1, vec![line(1)]);
    replica.client.app.update();
    replica
        .client
        .app
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs(4),
        ));
    replica.client.app.update();
    replica
        .client
        .app
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    replica.receipt(2, (0..17).map(line).collect());
    replica.receipt(3, vec![line(1)]);
    replica.client.app.update();
    assert!(replica.pickups().is_empty());
    replica
        .client
        .app
        .world_mut()
        .remove_resource::<voxel_ui::ConnectionStatus>();
    replica.client.app.update();
    replica.client.app.update();
    let pickups = replica.pickups();
    assert_eq!(pickups.len(), 16);
    assert_eq!(pickups.first().unwrap().components.damage, 2);
    assert_eq!(pickups.last().unwrap().components.damage, 1);
    assert_eq!(pickups.last().unwrap().count, 2);

    // Leaving and joining the same world must accept a new session starting at a lower tick.
    replica
        .client
        .app
        .world_mut()
        .resource_mut::<NextState<voxel_core::GameState>>()
        .set(voxel_core::GameState::Title);
    replica.client.app.update();
    replica
        .client
        .app
        .insert_resource(voxel_ui::ConnectionStatus::Server(
            ([127, 0, 0, 1], 25565).into(),
        ));
    let mut joining = Replica::join(replica.client);
    joining.receipt(99, vec![line(4)]);
    joining.client.app.update();
    joining.client.press("title.cancel");
    let mut fresh = Replica::join(joining.client);
    assert!(fresh.pickups().is_empty());
    fresh.receipt(1, vec![line(0)]);
    fresh.client.app.update();
    assert_eq!(fresh.pickups().len(), 1);
}

impl Replica {
    /// Run the normal player HUD and image assets without a display server or GPU.
    fn mapped() -> Self {
        let client = Client::configured(|app| {
            app.add_plugins((
                bevy::input::InputPlugin,
                // Use the shipped minimap art even when the network client runs without a GPU.
                AssetPlugin {
                    file_path: concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../assets"
                    )
                    .into(),
                    ..default()
                },
                TransformPlugin,
                voxel_scene::DroppedItemPlugin,
                voxel_ui::SettingsUi,
                voxel_player::VoxelPlayerPlugin,
            ))
            .init_asset::<Image>()
            .register_asset_loader(bevy::image::ImageLoader::new(
                bevy::image::CompressedImageFormats::empty(),
            ));
        });
        let mut replica = Self::join(client);
        // Keep the camera exactly over the Welcome spawn while the real-time upload clock advances.
        replica
            .client
            .app
            .world_mut()
            .resource_mut::<Time<Virtual>>()
            .pause();
        replica
            .client
            .app
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(70),
            ));
        replica
    }

    /// Read the rendered map input for world footprint (0,0), four pixels northwest of spawn.
    fn map_color(&mut self) -> [u8; 3] {
        let world = self.client.app.world_mut();
        let node = world
            .query::<(&Name, &ImageNode)>()
            .iter(world)
            .find(|(name, _)| name.as_str() == "Explored surface")
            .expect("map node")
            .1;
        let texture = world
            .resource::<Assets<Image>>()
            .get(&node.image)
            .expect("surface image");
        let offset = (45 * 98 + 45) * 4;
        texture
            .data
            .as_ref()
            .and_then(|data| data.get(offset..offset + 3))
            .expect("map texel")
            .try_into()
            .expect("RGB")
    }

    /// Poll the real asynchronous decoder, projection and HUD until the requested pixel is visible.
    fn wait_map(&mut self, expected: [u8; 3]) {
        let limit = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            self.client.app.update();
            let color = self.map_color();
            if color == expected {
                return;
            }
            assert!(
                std::time::Instant::now() < limit,
                "wanted {expected:?}, got {color:?}"
            );
            std::thread::yield_now();
        }
    }
}

/// Shared and encoded columns must publish the same complete surface and honor subscription identity.
#[test]
fn minimap_follows_installs_repairs_late_biomes_and_reopens() {
    use std::sync::Arc;
    use voxel_chunk::{Biome, BiomeTile};
    let mut replica = Replica::mapped();
    let conn = ConnectionId(0);
    let epoch = ChunkEpoch(1);
    let unknown = [23, 31, 36];
    let gray = [135, 131, 124];
    let brown = [179, 133, 85];
    let snow = [219, 227, 220];
    let blocks = &replica
        .client
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0;
    let [stone, wood, white] = ["stone", "oak_planks", "snow"]
        .map(|name| blocks.default_state(blocks.block_by_name(name).unwrap()));
    let biomes = Arc::new(BiomeTile {
        cells: [Biome::Plains; BiomeTile::CELLS],
    });
    // The bottom world layer is stone and the edited surface layer sits right above it.
    // Join installed layer 0 as air at revision 1, so the ground uses revision 2 to replace
    // it, while the surface layer starts at revision 1 to match the deltas' first base.
    let surface = ChunkPos::MIN_Y + 1;
    let column = |start, end| {
        ColumnData::builder()
            .key([0, 0])
            .start(start)
            .layers(
                (start..end)
                    .map(|y| {
                        if y < surface {
                            (2, Arc::new(Chunk::Uniform(stone)))
                        } else {
                            (1, Arc::new(Chunk::Uniform(BlockId::AIR)))
                        }
                    })
                    .collect(),
            )
            .build()
    };
    // The upper fragment arrives first. Even every layer is unknown until metadata is installed.
    for part in [
        column(surface, ChunkPos::MAX_Y),
        column(ChunkPos::MIN_Y, surface),
    ] {
        replica
            .server
            .send_shared_column(conn, epoch, part)
            .unwrap();
        replica.client.app.update();
        assert_eq!(replica.map_color(), unknown);
    }
    assert!(
        replica
            .client
            .app
            .world()
            .resource::<ChunkMap>()
            .0
            .ready(IVec2::ZERO)
    );
    let mut metadata = column(ChunkPos::MIN_Y, ChunkPos::MIN_Y + 1);
    metadata.biomes = Some(Arc::clone(&biomes));
    replica
        .server
        .send_shared_column(conn, epoch, metadata)
        .unwrap();
    replica.wait_map(gray);

    let edit = |base, state| {
        StreamS2C::ChunkDelta(
            ChunkDelta::builder()
                .epoch(epoch)
                .pos([0, surface, 0])
                .base_rev(base)
                .new_rev(base + 1)
                .edits(
                    [0, 1, 32, 33]
                        .map(|i| (i, voxel_chunk::CellEdit::Set(state)))
                        .to_vec(),
                )
                .build(),
        )
    };
    replica.server.send_stream(conn, edit(1, wood)).unwrap();
    replica.wait_map(brown);
    // A gap cannot reveal the new roof. A predecessor allows the suffix to replay on this same poll.
    replica.server.send_stream(conn, edit(3, white)).unwrap();
    replica.client.app.update();
    assert_eq!(replica.map_color(), brown);
    replica
        .server
        .send_stream(conn, edit(2, BlockId::AIR))
        .unwrap();
    replica.wait_map(snow);
    let repair = |rev, state| {
        StreamS2C::ChunkSnapshot(
            ChunkSnapshot::encode(
                epoch,
                [0, surface, 0],
                rev,
                &Chunk::Uniform(state),
            )
            .unwrap(),
        )
    };
    replica
        .server
        .send_stream(conn, repair(5, BlockId::AIR))
        .unwrap();
    replica.wait_map(gray);
    replica.server.send_stream(conn, repair(4, white)).unwrap();
    for _ in 0..8 {
        replica.client.app.update();
        assert_eq!(replica.map_color(), gray);
    }

    replica
        .server
        .send_control(
            conn,
            ControlS2C::UnloadColumns {
                epoch,
                keys: vec![[0, 0]],
            },
        )
        .unwrap();
    replica.client.app.update();
    let old = replica.map_color();
    assert_ne!(old, unknown);
    assert!(old.iter().all(|&c| c < 100));
    replica
        .server
        .send_control(
            conn,
            ControlS2C::OpenColumn {
                epoch,
                key: [0, 0],
                subscription: 1,
            },
        )
        .unwrap();
    replica.server.send_stream(conn, repair(99, white)).unwrap();
    replica.client.app.update();
    assert_eq!(replica.map_color(), old);
    // The new lifetime restarts from baseline revisions, now through compressed wire decoding.
    let mut fresh = column(ChunkPos::MIN_Y, ChunkPos::MAX_Y);
    fresh.biomes = Some(biomes);
    for packet in fresh.encode_for(epoch, 1).unwrap() {
        replica.server.send_stream(conn, packet).unwrap();
    }
    replica.wait_map(gray);
    replica
        .client
        .app
        .world_mut()
        .resource_mut::<NextState<voxel_core::GameState>>()
        .set(voxel_core::GameState::Title);
    replica.client.app.update();
    let mut joined = Replica::join(replica.client);
    joined.client.app.update();
    assert_eq!(joined.map_color(), unknown);
}

/// Neither projecting a real column nor invalidating it changes view demand or repair traffic.
#[test]
fn minimap_does_not_request_terrain() {
    use std::sync::Arc;
    use voxel_chunk::{Biome, BiomeTile, SkyScan};
    let demand = |enabled| {
        let mut client = Client::new();
        if enabled {
            client.app.init_resource::<voxel_player::ExploredMap>();
        }
        let mut replica = Replica::with_radius(client, 4);
        let sky = Arc::new(Chunk::Uniform(BlockId::AIR));
        let stack = ColumnData::builder()
            .key([0, 0])
            .start(ChunkPos::MIN_Y)
            .layers(
                (0..SkyScan::LAYERS)
                    .map(|_| (0, Arc::clone(&sky)))
                    .collect(),
            )
            .biomes(Some(Arc::new(BiomeTile {
                cells: [Biome::Forest; BiomeTile::CELLS],
            })))
            .build();
        replica
            .server
            .send_shared_column(ConnectionId(0), ChunkEpoch(1), stack)
            .unwrap();
        replica.client.app.update();
        replica.delta(1, 2, 1);
        replica.delta(5, 6, 1);
        for _ in 0..6 {
            replica.client.app.update();
        }
        replica
            .events()
            .into_iter()
            .filter_map(|e| match e {
                ServerEvent::Control {
                    message:
                        message @ (ControlC2S::RequestColumns { .. }
                        | ControlC2S::RequestChunkResync { .. }),
                    ..
                } => Some(message),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let baseline = demand(false);
    assert!(
        baseline
            .iter()
            .any(|m| matches!(m, ControlC2S::RequestColumns { .. }))
    );
    assert_eq!(
        baseline
            .iter()
            .filter(|m| matches!(m, ControlC2S::RequestChunkResync { .. }))
            .count(),
        1
    );
    assert_eq!(demand(true), baseline);
}

/// Recycle the same HUD entities across full sets of reliable arrivals and departures.
#[test]
fn minimap_reuses_one_slot_per_replicated_animal() {
    use std::sync::Arc;
    use voxel_core::{AnimalAction, AnimalKind};

    let mut replica = Replica::mapped();
    let conn = ConnectionId(0);
    let world = replica.client.app.world_mut();
    let clip = world
        .query::<(&Name, &ChildOf)>()
        .iter(world)
        .find(|(name, _)| name.as_str() == "Explored surface")
        .expect("terrain clip")
        .1
        .parent();
    // Child order determines which species is on top when neighboring icons overlap.
    let icons = |world: &World| {
        let mut slots = Vec::new();
        let mut shown = Vec::new();
        for id in world.get::<Children>(clip).unwrap().iter() {
            let node = world.entity(id);
            if node.get::<Name>().unwrap().as_str() != "Minimap animal" {
                continue;
            }
            slots.push(id);
            if *node.get::<Visibility>().unwrap() != Visibility::Hidden {
                let image = node.get::<ImageNode>().unwrap().image.id();
                let pose = node.get::<UiTransform>().unwrap().translation;
                shown.push((id, image, pose));
            }
        }
        (slots, shown)
    };
    let (pool, shown) = icons(world);
    assert_eq!(pool.len(), AnimalPose::MAX_VISIBLE);
    assert!(shown.is_empty());
    for round in 0..AnimalKind::ALL.len() {
        // Rotate species across rounds to exercise both overlap order and texture reuse.
        for (index, kind) in AnimalKind::ALL
            .into_iter()
            .cycle()
            .skip(round)
            .take(AnimalPose::MAX_VISIBLE)
            .enumerate()
        {
            let id = index as u64 + 1;
            let pose = AnimalPose::builder()
                .id(NetEntityId(id))
                .position([id as f32, 8., 8.])
                .velocity([0; 3])
                .yaw(0)
                .action(AnimalAction::Idle)
                .started(Tick(1))
                .build();
            replica
                .server
                .send_control(
                    conn,
                    ControlS2C::AnimalSpawned {
                        server_tick: Tick(1),
                        kind,
                        pose,
                        feed_cooldown: 0,
                    },
                )
                .unwrap();
        }
        replica.client.app.update();
        if round == 0 {
            // Reliable lifetimes can precede bulk terrain. Do not show their raw spawn poses.
            assert!(icons(replica.client.app.world()).1.is_empty());
            let air = Arc::new(Chunk::Uniform(BlockId::AIR));
            let column = ColumnData::builder()
                .key([0, 0])
                .start(ChunkPos::MIN_Y)
                .layers(vec![(2, air); voxel_chunk::SkyScan::LAYERS])
                .build();
            replica
                .server
                .send_shared_column(conn, ChunkEpoch(1), column)
                .unwrap();
            replica.client.app.update();
        }
        let (live, mut shown) = icons(replica.client.app.world());
        assert_eq!(live, pool);
        assert_eq!(shown.len(), AnimalPose::MAX_VISIBLE);
        // The first replica starts seven blocks west of the stationary player.
        shown.retain(|(_, _, pose)| *pose != Val2::px(-7., 0.));
        assert_eq!(shown.len(), AnimalPose::MAX_VISIBLE - 1);
        for id in 1..=AnimalPose::MAX_VISIBLE as u64 {
            replica
                .server
                .send_control(
                    conn,
                    ControlS2C::AnimalDespawned {
                        id: NetEntityId(id),
                    },
                )
                .unwrap();
            if id == 1 {
                // A single reliable departure must not move the remaining icons between slots.
                replica.client.app.update();
                assert_eq!(icons(replica.client.app.world()).1, shown);
            }
        }
        replica.client.app.update();
        let (empty, shown) = icons(replica.client.app.world());
        assert_eq!(empty, pool);
        assert!(shown.is_empty());
    }
    // The pool belongs to this connection's HUD, not to a global list of past animals.
    replica.server.disconnect(conn, "leave map".into());
    replica.client.app.update();
    replica.client.app.update();
    let world = replica.client.app.world();
    assert!(pool.into_iter().all(|slot| world.get_entity(slot).is_err()));
}

/// Delayed columns, late packets, split updates and duplicate meals share no global watermark.
#[test]
fn wildlife_baselines_gate_selection_and_delimit_pose_history() {
    use std::sync::Arc;
    use voxel_core::{AnimalAction, AnimalKind};
    use voxel_player::{AnimalMotion, AnimalTarget};
    let mut replica = Replica::new();
    let conn = ConnectionId(0);
    let pose = |id, x| {
        AnimalPose::builder()
            .id(NetEntityId(id))
            .position([x, 8., 8.])
            .velocity([0; 3])
            .yaw(65500)
            .action(AnimalAction::Walk)
            .started(Tick(1))
            .build()
    };
    let spawn = |id, x, tick| ControlS2C::AnimalSpawned {
        server_tick: Tick(tick),
        kind: AnimalKind::Sailbuck,
        pose: pose(id, x),
        feed_cooldown: 0,
    };
    let packet = |tick, animals| DatagramS2C::AnimalsSnapshot {
        server_tick: Tick(tick),
        animals,
    };
    let bodies = |app: &mut App| {
        let world = app.world_mut();
        let mut lives: Vec<_> = world
            .query::<(
                Entity,
                &AnimalTarget,
                &AnimalMotion,
                &Transform,
                &Visibility,
            )>()
            .iter(world)
            .map(|(e, t, m, p, v)| (t.id, e, *m, *p, *v))
            .collect();
        lives.sort_by_key(|life| life.0);
        lives
    };
    replica
        .server
        .send_datagram(conn, packet(90, vec![pose(1, 19.)]))
        .unwrap();
    replica.client.app.update();
    assert!(bodies(&mut replica.client.app).is_empty());
    for id in 1..=2 {
        replica
            .server
            .send_control(conn, spawn(id, 8., 10))
            .unwrap();
    }
    replica.client.app.update();
    let before = bodies(&mut replica.client.app);
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|b| b.4 == Visibility::Hidden));
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    let column = ColumnData::builder()
        .key([0, 0])
        .start(ChunkPos::MIN_Y)
        .layers(
            (0..voxel_chunk::SkyScan::LAYERS)
                .map(|_| (2, Arc::clone(&air)))
                .collect(),
        )
        .biomes(Some(Arc::new(voxel_chunk::BiomeTile {
            cells: [voxel_chunk::Biome::Meadow; voxel_chunk::BiomeTile::CELLS],
        })))
        .build();
    replica
        .server
        .send_shared_column(conn, ChunkEpoch(1), column)
        .unwrap();
    for _ in 0..4 {
        replica.client.app.update();
    }
    let mut new = pose(1, 10.);
    new.yaw = 36;
    for frame in [
        packet(16, vec![new]),
        packet(16, vec![pose(2, 9.)]),
        packet(14, vec![pose(1, 29.)]),
    ] {
        replica.server.send_datagram(conn, frame).unwrap();
    }
    replica.client.app.update();
    let mid = bodies(&mut replica.client.app);
    assert!(mid.iter().all(|b| b.4 != Visibility::Hidden));
    assert!((mid[0].3.translation.x - 9.).abs() < 0.001);
    assert!((mid[1].3.translation.x - 8.5).abs() < 0.001);
    assert!(mid[0].3.rotation.angle_between(Quat::IDENTITY) < 0.01);
    let meal = ControlS2C::AnimalAte {
        id: NetEntityId(1),
        started: Tick(16),
    };
    replica.server.send_control(conn, meal.clone()).unwrap();
    new.action = AnimalAction::Eat;
    new.started = Tick(16);
    replica
        .server
        .send_datagram(conn, packet(19, vec![new]))
        .unwrap();
    replica.client.app.update();
    assert_eq!(
        bodies(&mut replica.client.app)[0].2.action,
        AnimalAction::Eat
    );
    replica
        .client
        .app
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(200),
        ));
    for _ in 0..6 {
        replica.client.app.update();
    }
    replica.server.send_control(conn, meal).unwrap();
    replica.client.app.update();
    assert_ne!(
        bodies(&mut replica.client.app)[0].2.action,
        AnimalAction::Eat
    );
    let child = replica.client.app.world_mut().spawn(ChildOf(mid[0].1)).id();
    replica
        .server
        .send_control(conn, ControlS2C::AnimalDespawned { id: NetEntityId(1) })
        .unwrap();
    replica
        .server
        .send_datagram(conn, packet(72, vec![pose(1, 22.)]))
        .unwrap();
    replica.client.app.update();
    assert_eq!(bodies(&mut replica.client.app).len(), 1);
    assert!(replica.client.app.world().get_entity(child).is_err());
    replica.server.send_control(conn, spawn(1, 7., 90)).unwrap();
    replica
        .server
        .send_datagram(conn, packet(88, vec![pose(1, 28.)]))
        .unwrap();
    replica.client.app.update();
    let after = bodies(&mut replica.client.app);
    assert_ne!(after[0].1, mid[0].1);
    assert!((after[0].3.translation.x - 7.).abs() < 0.001);
    replica.server.disconnect(conn, "end wildlife test".into());
    replica.client.app.update();
    replica.client.app.update();
    assert!(bodies(&mut replica.client.app).is_empty());
}

impl Replica {
    /// Install a complete column so a single animal can be both visible and selectable.
    fn wildlife_arena() -> Self {
        let mut replica = Self::new();
        let column = ColumnData::builder()
            .key([0, 0])
            .start(ChunkPos::MIN_Y)
            .layers(
                (0..voxel_chunk::SkyScan::LAYERS)
                    .map(|_| {
                        (2, std::sync::Arc::new(Chunk::Uniform(BlockId::AIR)))
                    })
                    .collect(),
            )
            .biomes(None)
            .build();
        replica
            .server
            .send_shared_column(ConnectionId(0), ChunkEpoch(1), column)
            .expect("install the wildlife column");
        for _ in 0..4 {
            replica.client.app.update();
        }
        assert!(
            replica
                .client
                .app
                .world()
                .resource::<ChunkMap>()
                .0
                .ready(IVec2::ZERO)
        );
        replica
    }

    /// Deliver one transition over either transport path while keeping the local clock fixed.
    fn wildlife_action(
        &mut self,
        spawn: bool,
        tick: u64,
        action: voxel_core::AnimalAction,
        started: u64,
    ) {
        let pose = AnimalPose::builder()
            .id(NetEntityId(8))
            .position([8., 8., 8.])
            .velocity([0; 3])
            .yaw(0)
            .action(action)
            .started(Tick(started))
            .build();
        if spawn {
            self.server
                .send_control(
                    ConnectionId(0),
                    ControlS2C::AnimalSpawned {
                        server_tick: Tick(tick),
                        kind: voxel_core::AnimalKind::Sailbuck,
                        pose,
                        feed_cooldown: if action
                            == voxel_core::AnimalAction::Eat
                        {
                            150 - (tick - started) as u16
                        } else {
                            0
                        },
                    },
                )
                .expect("send the wildlife baseline");
        } else {
            self.server
                .send_datagram(
                    ConnectionId(0),
                    DatagramS2C::AnimalsSnapshot {
                        server_tick: Tick(tick),
                        animals: vec![pose],
                    },
                )
                .expect("send the wildlife transition");
        }
        self.client.app.update();
    }

    /// Read the public action and feeding gate of the only installed wildlife replica.
    fn wildlife_state(&mut self) -> (voxel_core::AnimalAction, bool) {
        let world = self.client.app.world_mut();
        let (motion, target, visibility) = world
            .query::<(
                &voxel_player::AnimalMotion,
                &voxel_player::AnimalTarget,
                &Visibility,
            )>()
            .single(world)
            .expect("one installed animal");
        assert_ne!(*visibility, Visibility::Hidden);
        (motion.action, target.full)
    }
}

/// A delayed baseline cannot reset the action clock behind the current authoritative roster.
#[test]
fn wildlife_late_spawn_does_not_replay_an_expired_meal() {
    use voxel_core::AnimalAction::*;
    let mut replica = Replica::wildlife_arena();
    replica.correct(200, Vec3::splat(8.), Vec3::ZERO);
    replica.wildlife_action(true, 100, Eat, 90);
    assert_eq!(replica.wildlife_state(), (Idle, true));
    // The roster clock keeps aging during a quiet interval, even with no further packets.
    replica
        .client
        .app
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(200),
        ));
    for _ in 0..7 {
        replica.client.app.update();
    }
    assert_eq!(replica.wildlife_state(), (Idle, false));
}

/// Recovery permanently interrupts playback without losing cooldown or deduplication.
#[test]
fn wildlife_recovery_cannot_replay_a_preempted_meal() {
    use voxel_core::AnimalAction::*;
    let mut replica = Replica::wildlife_arena();
    replica.wildlife_action(true, 200, Eat, 200);
    replica.wildlife_action(false, 203, Eat, 200);
    assert_eq!(replica.wildlife_state(), (Eat, true));
    replica.wildlife_action(false, 205, Recover, 205);
    replica.wildlife_action(false, 210, Idle, 210);
    assert_eq!(replica.wildlife_state(), (Recover, true));
    replica.wildlife_action(false, 213, Idle, 210);
    assert_eq!(replica.wildlife_state(), (Idle, true));
    replica
        .server
        .send_control(
            ConnectionId(0),
            ControlS2C::AnimalAte {
                id: NetEntityId(8),
                started: Tick(200),
            },
        )
        .unwrap();
    replica.client.app.update();
    assert_eq!(replica.wildlife_state(), (Idle, true));
}

/// Unchanged, stationary roots do not invalidate transform propagation or target metadata.
#[test]
fn wildlife_idle_roots_leave_change_ticks_and_scale_alone() {
    use voxel_core::AnimalAction;
    use voxel_player::AnimalTarget;
    let mut replica = Replica::wildlife_arena();
    replica.wildlife_action(true, 100, AnimalAction::Idle, 90);
    let app = &mut replica.client.app;
    let world = app.world_mut();
    let entity = world
        .query_filtered::<Entity, With<AnimalTarget>>()
        .single(world)
        .unwrap();
    world.get_mut::<Transform>(entity).unwrap().scale = Vec3::splat(1.25);
    let ticks = |app: &App| {
        let root = app.world().entity(entity);
        let pose = root.get_ref::<Transform>().unwrap();
        assert_eq!(pose.scale, Vec3::splat(1.25));
        (
            pose.last_changed(),
            root.get_ref::<AnimalTarget>().unwrap().last_changed(),
        )
    };
    let before = ticks(app);
    for _ in 0..4 {
        app.update();
        assert_eq!(ticks(app), before);
    }
}

/// A newly observed idle animal must not advertise feeding while its saved cooldown is active.
#[test]
fn wildlife_idle_baseline_restores_the_remaining_cooldown_only() {
    use voxel_core::{AnimalAction, AnimalKind};
    let mut replica = Replica::wildlife_arena();
    for (tick, remaining) in [(100, 120), (170, 50)] {
        let pose = AnimalPose::builder()
            .id(NetEntityId(8))
            .position([8., 8., 8.])
            .velocity([0; 3])
            .yaw(0)
            .action(AnimalAction::Idle)
            .started(Tick(tick))
            .build();
        replica
            .server
            .send_control(
                ConnectionId(0),
                ControlS2C::AnimalSpawned {
                    server_tick: Tick(tick),
                    kind: AnimalKind::Sailbuck,
                    pose,
                    feed_cooldown: remaining,
                },
            )
            .unwrap();
        replica.client.app.update();
        assert_eq!(replica.wildlife_state(), (AnimalAction::Idle, true));
        if tick == 100 {
            replica
                .server
                .send_control(
                    ConnectionId(0),
                    ControlS2C::AnimalDespawned { id: pose.id },
                )
                .unwrap();
            replica.client.app.update();
        }
    }
    replica.correct(219, Vec3::splat(8.), Vec3::ZERO);
    assert_eq!(replica.wildlife_state(), (AnimalAction::Idle, true));
    replica.correct(220, Vec3::splat(8.), Vec3::ZERO);
    assert_eq!(replica.wildlife_state(), (AnimalAction::Idle, false));
}
