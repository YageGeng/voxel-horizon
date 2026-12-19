//! Two complete headless gameplay clients sharing a manually stepped QUIC authority.

use super::{
    Client,
    impairment::{DatagramPath, ImpairedClient, STEP, Traffic},
};
use bevy::{
    ecs::system::RunSystemOnce, input::InputPlugin, prelude::*,
    time::TimeUpdateStrategy,
};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use voxel_assets::{Blocks, Items, WorldgenSettings};
use voxel_block::{BlockId, Face};
use voxel_chunk::ChunkPos;
use voxel_core::DayTime;
use voxel_game::net::{NetSession, RemoteInterpolator};
use voxel_net::{NetClient, QuicClient, QuicServer};
use voxel_physics::RayHit;
use voxel_player::{
    LocalIdentity, LocalPlayer, PlayerId, RemoteBlockAction, VisualOffset,
    VoxelPlayerPlugin,
};
use voxel_protocol::ControlC2S;
use voxel_server::{ServerConfig, ServerPlayer, ServerTransport};
use voxel_world::{ChunkData, ChunkMap, VoxelWorld};

struct Peer {
    client: Client,
    wire: Arc<Mutex<Traffic>>,
}

impl Peer {
    /// Installs the real player plugin and wraps the QUIC endpoint before sending Hello.
    fn join(addr: SocketAddr, seed: u64) -> Self {
        Self::configured(addr, seed, false, None)
    }

    /// Install optional rig assets and select the arena's actual terrain before sending Hello.
    fn configured(
        addr: SocketAddr,
        seed: u64,
        avatars: bool,
        terrain: Option<&WorldgenSettings>,
    ) -> Self {
        let mut client = Client::configured(|app| {
            app.add_plugins((
                InputPlugin,
                AssetPlugin::default(),
                TransformPlugin,
                voxel_scene::DroppedItemPlugin,
                voxel_ui::SettingsUi,
                VoxelPlayerPlugin,
            ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(STEP));
            if avatars {
                app.init_asset::<Mesh>().init_asset::<Image>().init_asset::<StandardMaterial>()
                    .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>().add_plugins(voxel_avatar::AvatarPlugin);
            }
        });
        // Natural harvesting needs the shipped settings on both sides of the digest.
        if let Some(settings) = terrain {
            client
                .app
                .insert_resource(WorldgenSettings(Arc::clone(&settings.0)));
        }
        let wire = Arc::new(Mutex::new(
            Traffic::builder()
                .up(DatagramPath::seeded(seed))
                .down(DatagramPath::seeded(seed + 1))
                .build(),
        ));
        let mut link = ImpairedClient::builder()
            .inner(Box::new(QuicClient::connect(addr).expect("QUIC client")))
            .traffic(Arc::clone(&wire))
            .build();
        let world = client.app.world();
        link.send_control(ControlC2S::Hello {
            content_digest: voxel_server::session_digest(
                world.resource::<Blocks>(),
                world.resource::<Items>(),
                *world.resource::<voxel_assets::GameplayHash>(),
                world.resource::<voxel_assets::WorldgenSettings>(),
            ),
            player_id: world.resource::<LocalIdentity>().0.clone(),
            display_name: format!("player-{seed}"),
            view_radius: 1,
        })
        .expect("hello");
        client.app.insert_resource(
            NetSession::builder().client(Box::new(link)).build(),
        );
        Self { client, wire }
    }

    /// Reads a block through this client's own chunk map.
    fn block(&self, cell: IVec3) -> Option<BlockId> {
        let world = self.client.app.world();
        let (pos, local) = ChunkPos::from_world(cell);
        world
            .get::<ChunkData>(*world.resource::<ChunkMap>().0.get(&pos)?)
            .map(|data| data.0.get(local))
    }

    /// Full column repair can supersede a delta. End-to-end tests require the resulting state.
    fn observed(&self, cell: IVec3, state: BlockId) -> bool {
        self.block(cell) == Some(state)
    }

    /// Counts the stacks installed in the actual local inventory mirror.
    fn count(&mut self) -> u32 {
        let world = self.client.app.world_mut();
        world
            .query_filtered::<&voxel_player::Inventory, With<LocalPlayer>>()
            .single(world)
            .expect("local inventory")
            .slots
            .as_ref()
            .iter()
            .flatten()
            .map(|s| u32::from(s.count))
            .sum()
    }

    /// Reads the physical center directly from the mirrored ground-item component.
    fn drop_center(&mut self) -> Option<Vec3> {
        let world = self.client.app.world_mut();
        world
            .query::<&voxel_world::DroppedItem>()
            .single(world)
            .ok()
            .map(voxel_world::DroppedItem::position)
    }

    /// Reads the only interpolated remote body in a two-player world.
    fn remote(&mut self) -> Vec3 {
        let world = self.client.app.world_mut();
        world
            .query_filtered::<&Transform, With<RemoteInterpolator>>()
            .single(world)
            .expect("remote body")
            .translation
    }

    /// Reads the camera displacement remaining after the most recent correction.
    fn offset(&mut self) -> f32 {
        let world = self.client.app.world_mut();
        world
            .query_filtered::<&VisualOffset, With<LocalPlayer>>()
            .single(world)
            .expect("camera correction")
            .0
            .length()
    }
}

struct Game {
    server: App,
    a: Peer,
    b: Peer,
}

impl Game {
    const A: Vec3 = Vec3::new(4.5, 240., 4.5);
    const B: Vec3 = Vec3::new(7.5, 240., 5.5);

    /// Waits for real baselines before preparing a level runway above generated terrain.
    fn new() -> Self {
        Self::with_wildlife(None)
    }

    /// A saved animal starts dormant until the same runway and player baselines are ready.
    fn with_wildlife(save: Option<voxel_world::WorldSave>) -> Self {
        let wildlife = save.is_some();
        let listener = QuicServer::bind(([127, 0, 0, 1], 0).into())
            .expect("server socket");
        let addr = listener.local_addr();
        let mut server = ServerConfig::builder()
            .seed(4)
            .world_name("M2".into())
            .save(save)
            .view_radius(1)
            .build()
            .into_app(Client::rules(), ServerTransport::Dedicated(listener))
            .expect("server app");
        server.insert_resource(TimeUpdateStrategy::ManualDuration(STEP));
        let mut game = Self {
            server,
            a: Peer::join(addr, 4),
            b: Peer::join(addr, 17),
        };
        game.until(|g| {
            [&g.a, &g.b].iter().all(|peer| {
                peer.block(Self::A.as_ivec3()) == Some(BlockId::AIR)
            })
        });
        let stone = game.state("stone");
        game.server
            .world_mut()
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                for x in 3..23 {
                    for z in 3..7 {
                        terrain
                            .set_block(IVec3::new(x, 239, z), stone)
                            .expect("runway");
                    }
                }
            })
            .expect("prepare arena");
        let a = game
            .a
            .client
            .app
            .world()
            .resource::<LocalIdentity>()
            .0
            .clone();
        let b = game
            .b
            .client
            .app
            .world()
            .resource::<LocalIdentity>()
            .0
            .clone();
        let observer = if wildlife {
            Self::B + Vec3::X * 13.
        } else {
            Self::B
        };
        if wildlife {
            // Give only the actor food and admit a real inventory sync before the test click.
            let world = game.server.world_mut();
            let item = world
                .resource::<Items>()
                .0
                .by_name(&"horizon:reed".parse().expect("reed ID"))
                .expect("reed item");
            let mut actor = world
                .query::<&mut ServerPlayer>()
                .iter_mut(world)
                .find(|p| p.id == a)
                .expect("online actor");
            actor.inventory = [(0, voxel_inventory::ItemStack::new(item, 1))]
                .into_iter()
                .collect();
            for slot in [1, 0] {
                game.a
                    .client
                    .app
                    .world_mut()
                    .write_message(RemoteBlockAction::SelectHotbar { slot });
            }
        }
        game.position(&a, Self::A);
        game.position(&b, observer);
        game.until(|g| {
            [&g.a, &g.b]
                .iter()
                .all(|p| p.observed(Self::A.as_ivec3() - IVec3::Y, stone))
                && g.a.client.feet().distance(Self::A) < 0.01
                && g.b.remote().distance(Self::A) < 0.01
                && g.b.client.feet().distance(observer) < 0.01
        });
        game
    }

    /// Moves only the authoritative body to stage initial conditions or trigger a correction.
    fn position(&mut self, id: &PlayerId, feet: Vec3) {
        let world = self.server.world_mut();
        let (mut p, mut anchor) = world
            .query::<(&mut ServerPlayer, &mut Transform)>()
            .iter_mut(world)
            .find(|(p, _)| p.id == *id)
            .expect("accepted peer");
        p.motion.position = feet;
        p.motion.velocity = Vec3::ZERO;
        anchor.translation = feet;
    }

    /// Seeds an actual authoritative stack for placement and throw scenarios.
    fn equip(&mut self, state: BlockId, count: u8) {
        let id = &self.a.client.app.world().resource::<LocalIdentity>().0;
        let world = self.server.world_mut();
        let kind = world.resource::<Blocks>().0.state(state).block;
        let item = world
            .resource::<Items>()
            .0
            .block_item(kind)
            .expect("block item");
        world
            .query::<&mut ServerPlayer>()
            .iter_mut(world)
            .find(|p| p.id == *id)
            .expect("actor")
            .inventory = [(0, voxel_inventory::ItemStack::new(item, count))]
            .into_iter()
            .collect();
    }

    /// Reads authoritative feet independently of both clients' positions.
    fn authority(&mut self) -> Vec3 {
        let id = &self.a.client.app.world().resource::<LocalIdentity>().0;
        let w = self.server.world_mut();
        w.query::<&ServerPlayer>()
            .iter(w)
            .find(|p| p.id == *id)
            .expect("actor")
            .motion
            .position
    }

    /// Resolves the server pack's default state by name.
    fn state(&self, name: &str) -> BlockId {
        let registry = &self.server.world().resource::<Blocks>().0;
        registry.default_state(registry.block_by_name(name).expect("block"))
    }

    /// Advances all three simulations once and yields to asynchronous loopback I/O.
    fn step(&mut self) {
        self.server.update();
        self.a.client.app.update();
        self.b.client.app.update();
        std::thread::sleep(Duration::from_millis(1));
    }

    /// Bounds the wait for an externally visible condition under asynchronous QUIC delivery.
    #[track_caller]
    fn until(&mut self, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(25);
        while !ready(self) {
            assert!(Instant::now() < deadline, "replication timed out");
            self.step();
        }
    }

    /// Sends a real interaction message and requires a matching authoritative acknowledgement.
    fn action(
        &mut self,
        action: RemoteBlockAction,
        cell: IVec3,
        accepted: bool,
    ) {
        self.a.client.app.world_mut().write_message(action);
        self.until(|g| !g.a.wire.lock().expect("traffic").acks.is_empty());
        assert_eq!(
            self.a.wire.lock().expect("traffic").acks.pop_front(),
            Some((cell.to_array(), accepted))
        );
    }

    /// Attempts placement through the same message emitted by gameplay.
    fn place(&mut self, cell: IVec3, state: BlockId, accepted: bool) {
        self.action(
            RemoteBlockAction::PlaceBlock {
                hit: RayHit {
                    cell,
                    face: Face::Up,
                    point: cell.as_vec3() + Vec3::splat(0.5),
                },
                direction: (cell.as_vec3() + Vec3::splat(0.5)
                    - Self::A
                    - Vec3::Y * 1.62)
                    .normalize(),
                state,
                sneaking: false,
            },
            cell,
            accepted,
        );
    }
}

/// Prediction leads authority; delayed remote playback stays continuous through a sprint and jump.
#[test]
fn impaired_movement_and_reconciliation() {
    let mut game = Game::new();
    // Start the measured loss sequences after asynchronous world generation has finished.
    for (peer, up, down) in [(&game.a, 4, 17), (&game.b, 3, 5)] {
        let mut wire = peer.wire.lock().expect("traffic");
        wire.up = DatagramPath::seeded(up);
        wire.down = DatagramPath::seeded(down);
    }
    let mut previous = game.b.remote();
    let mut moving_frames = 0;
    let mut peak = Game::A.y;
    let mut lead = 0f32;
    let mut walking_speed = 0f32;
    let mut sprinting_speed = 0f32;
    for tick in 0..128 {
        let mut keys = game
            .a
            .client
            .app
            .world_mut()
            .resource_mut::<ButtonInput<KeyCode>>();
        match tick {
            0 => keys.press(KeyCode::KeyD),
            32 => keys.press(KeyCode::ControlLeft),
            48 => keys.press(KeyCode::Space),
            50 => keys.release(KeyCode::Space),
            96 => keys.release_all(),
            _ => {},
        }
        game.step();
        let local = game.a.client.feet();
        let remote = game.b.remote();
        let authority = game.authority();
        let world = game.a.client.app.world_mut();
        let speed = world
            .query_filtered::<&voxel_player::Velocity, With<LocalPlayer>>()
            .single(world)
            .expect("predicted velocity")
            .0
            .x;
        match tick {
            8..32 => walking_speed = walking_speed.max(speed),
            40..96 => sprinting_speed = sprinting_speed.max(speed),
            _ => {},
        }
        assert!(local.y >= 239.99 && authority.y >= 239.99);
        peak = peak.max(local.y);
        lead = lead.max(local.x - authority.x);
        let distance = remote.distance(previous);
        assert!(distance < 0.65, "remote step {distance}");
        moving_frames += usize::from(distance > 0.005);
        previous = remote;
    }
    for peer in [&game.a, &game.b] {
        let wire = peer.wire.lock().expect("traffic");
        assert!(wire.up.dropped > 0 && wire.down.dropped > 0);
    }
    assert!(
        walking_speed > 0. && sprinting_speed > 1.15 * walking_speed,
        "walk {walking_speed}, sprint {sprinting_speed}"
    );
    assert!(peak > 240.5, "jump apex {peak}");
    assert!(lead > 0.08, "prediction lead {lead}");
    assert!(moving_frames > 45, "{moving_frames} interpolated steps");
    // Delayed inputs can still advance the authority after the last sampled sprint tick.
    game.until(|g| {
        let current = g.authority();
        g.b.remote().distance(current) < 0.03
            && g.a.client.feet().distance(current) < 0.03
    });
    let settled = game.authority();
    assert!(settled.x > Game::A.x + 5.);
    // A controlled sub-block authority change makes the smoothing check non-vacuous.
    let id = game
        .a
        .client
        .app
        .world()
        .resource::<LocalIdentity>()
        .0
        .clone();
    game.position(&id, settled + Vec3::Z * 0.75);
    game.until(|g| g.a.offset() > 0.4);
    let mut last = game.a.offset();
    for _ in 0..24 {
        game.step();
        let next = game.a.offset();
        // Visual correction has a 100 ms time constant at any frame rate.
        let expected = last * (-STEP.as_secs_f32() / 0.10).exp();
        assert!(
            next < last && (next - expected).abs() < 1e-4,
            "offset {last} -> {next}"
        );
        last = next;
    }
    assert!(last < 0.03);
    let authority = game.authority();
    assert!(
        game.a.client.feet().distance(authority) < 0.03
            && game.b.remote().distance(authority) < 0.03
    );
}

/// Early mining and an occupied placement are rejected before valid edits reach both mirrors.
#[test]
fn authoritative_mining_and_placement() {
    use voxel_player::BlockCommitted;
    #[derive(Default, Resource)]
    struct Confirmations(Vec<BlockCommitted>);

    let mut g = Game::new();
    // Observe both clients through real QUIC traffic, including the rejected attempts.
    for peer in [&mut g.a, &mut g.b] {
        peer.client
            .app
            .init_resource::<Confirmations>()
            .add_observer(
                |event: On<'_, '_, BlockCommitted>,
                 mut log: ResMut<'_, Confirmations>| {
                    log.0.push(*event);
                },
            );
    }
    let cell = IVec3::new(5, 240, 4);
    let dirt = g.state("dirt");
    g.place(cell, dirt, false);
    g.equip(dirt, 2);
    g.place(cell, dirt, true);
    g.until(|g| g.a.count() == 1);
    g.until(|g| g.a.observed(cell, dirt) && g.b.observed(cell, dirt));
    g.action(
        RemoteBlockAction::StartMining {
            cell,
            expected: dirt,
            slot: 0,
        },
        cell,
        true,
    );
    g.action(
        RemoteBlockAction::FinishMining {
            cell,
            expected: dirt,
        },
        cell,
        false,
    );
    for peer in [&g.a, &g.b] {
        assert_eq!(peer.block(cell), Some(dirt));
    }
    for _ in 0..128 {
        g.step();
    }
    g.action(
        RemoteBlockAction::FinishMining {
            cell,
            expected: dirt,
        },
        cell,
        true,
    );
    g.until(|g| {
        g.a.observed(cell, BlockId::AIR) && g.b.observed(cell, BlockId::AIR)
    });
    let occupied = Game::B.as_ivec3();
    g.place(occupied, dirt, false);
    for peer in [&g.a, &g.b] {
        assert_eq!(peer.block(occupied), Some(BlockId::AIR));
    }
    // With the observer clear, the identical request must now succeed.
    let id = g.b.client.app.world().resource::<LocalIdentity>().0.clone();
    g.position(&id, Game::B + 2. * Vec3::X);
    g.place(occupied, dirt, true);
    g.until(|g| g.a.observed(occupied, dirt) && g.b.observed(occupied, dirt));
    assert_eq!(
        g.a.client.app.world().resource::<Confirmations>().0,
        [
            BlockCommitted::Place { cell, state: dirt },
            BlockCommitted::Break { cell, state: dirt },
            BlockCommitted::Place {
                cell: occupied,
                state: dirt
            },
        ]
    );
    assert!(
        g.b.client
            .app
            .world()
            .resource::<Confirmations>()
            .0
            .is_empty()
    );
}

impl Game {
    /// Load a real deposit on a dedicated server, with both QUIC clients using the stock pack.
    fn geology() -> Self {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .expect("shipped pack");
        let listener =
            QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("server");
        let addr = listener.local_addr();
        let a = Peer::configured(addr, 4, false, Some(&rules.worldgen));
        let b = Peer::configured(addr, 17, false, Some(&rules.worldgen));
        // A's scratch profile owns this world and cleans it up after the server drops.
        let level = voxel_world::Level::builder()
            .name("Geology".into())
            .seed(20261128)
            .spawn(Some([19117, 141, 4531]))
            .build();
        let save = voxel_world::WorldSave::create(
            a.client.dir.join("shale"),
            &level,
            Arc::clone(&rules.blocks.0),
        )
        .expect("geology world");
        let mut server = ServerConfig::builder()
            .seed(level.seed)
            .world_name(level.name)
            .save(Some(save))
            .view_radius(1)
            .build()
            .into_app(rules, ServerTransport::Dedicated(listener))
            .expect("dedicated authority");
        server.insert_resource(TimeUpdateStrategy::ManualDuration(STEP));
        let mut game = Self { server, a, b };
        let nugget = IVec3::new(19114, 141, 4533);
        game.until(|g| {
            g.a.block(nugget).is_some() && g.b.block(nugget).is_some()
        });
        let blocks = &game.server.world().resource::<Blocks>().0;
        for (at, name) in [
            (nugget, "ground_limonite_nugget"),
            (IVec3::new(19120, 141, 4533), "loose_shale"),
            (IVec3::new(19114, 126, 4533), "ore_limonite[host=shale]"),
        ] {
            let state = blocks.state_by_name(name).expect("natural state");
            for peer in [&game.a, &game.b] {
                assert_eq!(peer.block(at), Some(state), "natural {at} {name}");
            }
        }
        game
    }

    /// Expose the natural ore and synchronize stone picks without a client-side inventory edit.
    fn enter_mine(&mut self, cell: IVec3) {
        let world = self.server.world_mut();
        let pick = world
            .resource::<Items>()
            .0
            .by_name(&"stone_pickaxe".parse().expect("pick ID"))
            .expect("stone pick");
        world
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                for x in 0..=3 {
                    for y in 1..=2 {
                        terrain
                            .set_block(cell + IVec3::new(x, y, 0), BlockId::AIR)
                            .expect("mine passage");
                    }
                }
            })
            .expect("clear headroom");
        let feet = cell.as_vec3() + Vec3::new(3.5, 1., 0.5);
        for (mut p, mut anchor) in world
            .query::<(&mut ServerPlayer, &mut Transform)>()
            .iter_mut(world)
        {
            assert_eq!(
                p.inventory.insert(voxel_inventory::ItemStack::new(pick, 1)),
                0
            );
            p.motion.position = feet;
            p.motion.velocity = Vec3::ZERO;
            anchor.translation = feet;
        }
        for peer in [&mut self.a, &mut self.b] {
            for slot in [1, 0] {
                peer.client
                    .app
                    .world_mut()
                    .write_message(RemoteBlockAction::SelectHotbar { slot });
            }
        }
        self.until(|g| {
            g.a.count() == 1
                && g.b.count() == 1
                && g.a.observed(cell + IVec3::Y, BlockId::AIR)
                && g.b.observed(cell + IVec3::Y, BlockId::AIR)
        });
    }

    /// Arm both timers before either finish, then submit both finishes in the same client frame.
    fn race_for(
        &mut self,
        cell: IVec3,
        expected: BlockId,
        ticks: usize,
    ) -> usize {
        let ready =
            |peer: &Peer| !peer.wire.lock().expect("traffic").acks.is_empty();
        for peer in [&mut self.a, &mut self.b] {
            peer.client.app.world_mut().write_message(
                RemoteBlockAction::StartMining {
                    cell,
                    expected,
                    slot: 0,
                },
            );
        }
        self.until(|g| ready(&g.a) && ready(&g.b));
        for _ in 0..ticks {
            self.step();
        }
        for peer in [&mut self.a, &mut self.b] {
            assert_eq!(
                peer.wire.lock().expect("traffic").acks.pop_front(),
                Some((cell.to_array(), true))
            );
            peer.client.app.world_mut().write_message(
                RemoteBlockAction::FinishMining { cell, expected },
            );
        }
        self.until(|g| {
            ready(&g.a)
                && ready(&g.b)
                && g.a.observed(cell, BlockId::AIR)
                && g.b.observed(cell, BlockId::AIR)
                && g.a.drop_center().is_some()
                && g.b.drop_center().is_some()
        });
        [&self.a, &self.b]
            .into_iter()
            .map(|peer| {
                let (at, ok) = peer
                    .wire
                    .lock()
                    .expect("traffic")
                    .acks
                    .pop_front()
                    .expect("finish ack");
                assert_eq!(at, cell.to_array());
                usize::from(ok)
            })
            .sum()
    }
}

/// Account for loose and mined items independently on two complete QUIC clients.
#[test]
fn geology_dual_quic_race_awards_once() {
    use voxel_world::DroppedItem;
    for (cell, name, recipient, ticks) in [
        (IVec3::new(19114, 141, 4533), "limonite_nugget", 0, 0),
        (IVec3::new(19120, 141, 4533), "shale_pebble", 1, 0),
        (IVec3::new(19114, 126, 4533), "raw_limonite", 0, 40),
    ] {
        let mut game = Game::geology();
        let expected = game.a.block(cell).unwrap();
        let item = game
            .server
            .world()
            .resource::<Items>()
            .0
            .by_name(&name.parse().unwrap())
            .unwrap();
        let drop = voxel_inventory::ItemStack::new(item, 1);
        if ticks > 0 {
            game.enter_mine(cell);
        }
        let before = game.a.count() + game.b.count();
        let accepted = game.race_for(cell, expected, ticks);
        assert_eq!(game.a.count() + game.b.count(), before);
        for app in [
            &mut game.server,
            &mut game.a.client.app,
            &mut game.b.client.app,
        ] {
            let world = app.world_mut();
            assert_eq!(
                world.query::<&DroppedItem>().single(world).unwrap().stack(),
                drop
            );
        }
        let id = [&game.a, &game.b][recipient]
            .client
            .app
            .world()
            .resource::<LocalIdentity>()
            .0
            .clone();
        game.position(&id, cell.as_vec3() + Vec3::new(0.5, 0., 0.5));
        game.until(|g| {
            g.a.count() + g.b.count() > before
                && g.a.drop_center().is_none()
                && g.b.drop_center().is_none()
        });
        // Replay both finishes after collection. Reliable acks follow every earlier receipt.
        for peer in [&mut game.a, &mut game.b] {
            peer.client.app.world_mut().write_message(
                RemoteBlockAction::FinishMining { cell, expected },
            );
        }
        game.until(|g| {
            [&g.a, &g.b]
                .iter()
                .all(|p| !p.wire.lock().unwrap().acks.is_empty())
        });
        let mut private_receipts = 0;
        for (index, peer) in [&mut game.a, &mut game.b].into_iter().enumerate()
        {
            let wire = peer.wire.lock().unwrap();
            assert_eq!(wire.acks, [(cell.to_array(), false)]);
            private_receipts += wire.pickups.len();
            let world = peer.client.app.world_mut();
            assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 0);
            let bag = world
                .query_filtered::<&voxel_player::Inventory, With<LocalPlayer>>()
                .single(world)
                .unwrap();
            if index == recipient {
                assert_eq!(wire.pickups, [1]);
                assert_eq!(bag.slots.stack(usize::from(ticks > 0)), Some(drop));
            } else {
                assert!(wire.pickups.is_empty());
                assert!(
                    bag.slots
                        .as_ref()
                        .iter()
                        .flatten()
                        .all(|stack| stack.item != item)
                );
            }
        }
        let awarded = game.a.count() + game.b.count() - before;
        assert_eq!((accepted, awarded, private_receipts), (1, 1, 1));
        let world = game.server.world_mut();
        assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 0);
    }
}

/// Server fluid ticks reach both mirrors, whose clocks adopt the same fresh reliable sync.
#[test]
fn flowing_water_and_daytime() {
    let mut g = Game::new();
    let source = IVec3::new(6, 242, 4);
    let water = g.state("water");
    let below = source - IVec3::Y;
    g.equip(water, 1);
    g.place(source, water, true);
    g.until(|g| g.a.observed(source, water) && g.b.observed(source, water));
    g.until(|g| {
        let Some(flow) = g.a.block(below) else {
            return false;
        };
        let registry = &g.server.world().resource::<Blocks>().0;
        // A generic wet cell could be a lost falling level on both mirrors.
        registry.state(flow).fluid == Some(voxel_block::FluidLevel::FALLING)
            && g.a.observed(below, flow)
            && g.b.observed(below, flow)
    });
    let start = g.server.world().resource::<DayTime>().ticks;
    g.until(|g| {
        let day = g.server.world().resource::<DayTime>();
        [&g.a, &g.b].iter().all(|p| {
            let local = p.client.app.world().resource::<DayTime>();
            let sample = p.wire.lock().expect("traffic").clock;
            sample == Some(local.ticks)
                && local.ticks >= start + u64::from(voxel_core::DayTime::TPS)
                && local.advance == day.advance
                && day.ticks.abs_diff(local.ticks) <= 3
        })
    });
}

/// A thrown stack leaves one mirrored bag, appears in both worlds and enters only the guest's bag.
#[test]
fn thrown_stack_crosses_clients() {
    let mut g = Game::new();
    let dirt = g.state("dirt");
    g.equip(dirt, 2);
    // Face along the runway so the thrown stack lands on the prepared floor.
    let mut query =
        g.a.client
            .app
            .world_mut()
            .query_filtered::<&mut voxel_player::Look, With<LocalPlayer>>();
    query
        .single_mut(g.a.client.app.world_mut())
        .expect("look")
        .yaw = -std::f32::consts::FRAC_PI_2;
    for _ in 0..32 {
        g.step();
    }
    g.a.client
        .app
        .world_mut()
        .write_message(RemoteBlockAction::DropHeld { all: false });
    g.until(|g| {
        g.a.count() == 1
            && g.a.drop_center().is_some()
            && g.b.drop_center().is_some()
    });
    let guest = g.b.client.app.world().resource::<LocalIdentity>().0.clone();
    // Move the recipient to the actual server landing point, while pickup is still delayed.
    g.until(|g| {
        let world = g.server.world_mut();
        world
            .query::<&voxel_world::DroppedItem>()
            .single(world)
            .is_ok_and(|drop| drop.at_rest())
    });
    let world = g.server.world_mut();
    let center = world
        .query::<&voxel_world::DroppedItem>()
        .single(world)
        .expect("landed")
        .position();
    g.position(&guest, Vec3::new(center.x, 240., center.z));
    g.until(|g| {
        g.b.count() == 1
            && g.a.drop_center().is_none()
            && g.b.drop_center().is_none()
    });
    assert_eq!(g.a.count(), 1);
    // A moving drop disappears for both peers. Only the actual collector sees its receipt.
    assert!(g.a.wire.lock().unwrap().pickups.is_empty());
    assert_eq!(g.b.wire.lock().unwrap().pickups, [1]);
}

impl Peer {
    /// Reads slot zero through the exact generation shown by this client's screen.
    fn chest_count(&self) -> Option<u8> {
        use voxel_player::{InventoryMenu, MenuBlock, Screen};
        let world = self.client.app.world();
        let Screen::Inventory(Some(MenuBlock::Chest(id))) =
            world.resource::<InventoryMenu>().screen()?
        else {
            return None;
        };
        Some(
            world
                .resource::<voxel_world::Chests>()
                .get(id)?
                .stack(0)
                .map_or(0, |s| s.count),
        )
    }
}

/// Two gameplay clients competing for the last chest item converge on one owner.
#[test]
fn simultaneous_chest_transfers_conserve_the_item() {
    use voxel_inventory::{ContainerOp, ContainerSlot, ItemStack};
    use voxel_player::RemoteContainerAction;
    let mut game = Game::new();
    let chest = game.state("chest");
    let cell = IVec3::new(6, 240, 4);
    let coal = game
        .server
        .world()
        .resource::<Items>()
        .0
        .by_name(&"horizon:coal".parse().expect("name"))
        .expect("coal");
    game.server
        .world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(cell, chest).expect("install");
            let id = terrain.open_chest(cell).expect("open");
            terrain
                .chest_mut(id)
                .expect("slots")
                .insert(ItemStack::new(coal, 1));
        })
        .expect("seed chest");
    for peer in [&mut game.a, &mut game.b] {
        peer.client
            .app
            .world_mut()
            .write_message(RemoteContainerAction::Open { cell });
    }
    game.until(|g| {
        g.a.chest_count() == Some(1) && g.b.chest_count() == Some(1)
    });
    for peer in [&mut game.a, &mut game.b] {
        peer.client.app.world_mut().write_message(
            RemoteContainerAction::Action {
                op: ContainerOp::QuickMove(ContainerSlot::Chest(0)),
            },
        );
    }
    game.until(|g| {
        g.a.chest_count() == Some(0)
            && g.b.chest_count() == Some(0)
            && g.a.count() + g.b.count() == 1
    });
    let w = game.server.world_mut();
    let owners: Vec<_> = w
        .query::<&ServerPlayer>()
        .iter(w)
        .flat_map(|p| p.inventory.as_ref().iter().flatten())
        .collect();
    assert!(matches!(owners.as_slice(),[s] if s.item==coal && s.count==1));
    // A chest quick move changes ownership without picking anything up from the ground.
    for peer in [game.a, game.b] {
        assert!(peer.wire.lock().unwrap().pickups.is_empty());
    }
}

/// A table uses all nine private cells and returns its inputs when the owner walks away.
#[test]
fn distant_crafter_closes_only_their_table() {
    use voxel_inventory::{ContainerOp, ContainerSlot};
    use voxel_player::{
        Inventory, InventoryMenu, MenuBlock, RemoteContainerAction, Screen,
    };
    let mut game = Game::new();
    let cell = IVec3::new(6, 240, 4);
    let table = game.state("crafting_table");
    game.server
        .world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(cell, table)
        })
        .expect("world edit")
        .expect("table");
    game.equip(game.state("oak_log"), 2);
    for peer in [&mut game.a, &mut game.b] {
        peer.client
            .app
            .world_mut()
            .write_message(RemoteContainerAction::Open { cell });
    }
    let screen = Screen::Inventory(Some(MenuBlock::CraftingTable(cell)));
    game.until(|g| {
        [&g.a, &g.b].iter().all(|p| {
            p.client.app.world().resource::<InventoryMenu>().screen()
                == Some(screen)
        })
    });
    for op in [
        ContainerOp::Click(ContainerSlot::Player(0)),
        ContainerOp::Half(ContainerSlot::CraftingGrid(8)),
    ] {
        game.a
            .client
            .app
            .world_mut()
            .write_message(RemoteContainerAction::Action { op });
    }
    let grid = |p: &mut Peer| {
        let w = p.client.app.world_mut();
        let bag = w
            .query_filtered::<&Inventory, With<LocalPlayer>>()
            .single(w)
            .expect("local bag");
        (
            bag.crafting.stack(8).map(|s| s.count),
            bag.carried.map(|s| s.count),
        )
    };
    game.until(|g| grid(&mut g.a) == (Some(1), Some(1)));
    assert_eq!(grid(&mut game.b), (None, None));
    let actor = game
        .a
        .client
        .app
        .world()
        .resource::<LocalIdentity>()
        .0
        .clone();
    game.position(&actor, Game::A + Vec3::X * 12.);
    game.until(|g| {
        g.a.client
            .app
            .world()
            .resource::<InventoryMenu>()
            .screen()
            .is_none()
            && g.a.count() == 2
    });
    assert_eq!(grid(&mut game.a), (None, None));
    assert_eq!(
        game.b
            .client
            .app
            .world()
            .resource::<InventoryMenu>()
            .screen(),
        Some(screen)
    );
}

/// The same selection live-swaps after QUIC delivery and loads directly on a warm peer.
#[test]
fn catalog_download_and_cached_remote_wearer() {
    use voxel_avatar::{AvatarAppearance, AvatarLibrary};
    use voxel_ui::GameSettings;
    let fixture = super::models::ModelDirectory::create();
    let bytes =
        std::fs::read(fixture.0.join("visitor.zip")).expect("fixture bytes");
    let hash = blake3::hash(&bytes);
    let listener =
        QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("listener");
    let addr = listener.local_addr();
    let server = ServerConfig::builder()
        .seed(4)
        .world_name("YSM".into())
        .view_radius(1)
        .models_dir(Some(fixture.0.clone()))
        .build()
        .into_app(Client::rules(), ServerTransport::Dedicated(listener))
        .expect("server");
    let mut game = Game {
        server,
        a: Peer::join(addr, 4),
        b: Peer::join(addr, 17),
    };
    let cached = |peer: &Peer| {
        peer.client
            .dir
            .join("ysm_cache")
            .join(format!("{}.zip", hash.to_hex()))
    };
    let cold = cached(&game.a);
    let warm = cached(&game.b);
    std::fs::create_dir_all(warm.parent().expect("cache directory"))
        .expect("mkdir");
    std::fs::write(&warm, &bytes).expect("seed warm cache");
    // A corrupt pre-existing entry must not count as a cache hit.
    std::fs::create_dir_all(cold.parent().expect("cache directory"))
        .expect("mkdir");
    std::fs::write(&cold, vec![0; bytes.len()]).expect("seed stale cache");
    let settings = &mut game
        .a
        .client
        .app
        .world_mut()
        .resource_mut::<GameSettings>()
        .avatar;
    settings.model = "visitor.zip".into();
    settings.texture = "blue".into();
    game.until(|g| {
        let world = g.a.client.app.world_mut();
        g.a.wire.lock().expect("traffic").model_requests == 1
            && world
                .query_filtered::<&AvatarAppearance, With<LocalPlayer>>()
                .single(world)
                .is_ok_and(|a| a == &AvatarAppearance::default())
    });
    game.until(|g| {
        let a = g.a.client.app.world_mut();
        let b = g.b.client.app.world_mut();
        let selected = |appearance: &AvatarAppearance| {
            appearance.model == "visitor.zip" && appearance.texture == "blue"
        };
        a.query_filtered::<&AvatarAppearance, With<LocalPlayer>>()
            .single(a)
            .is_ok_and(selected)
            && b.query_filtered::<&AvatarAppearance, With<RemoteInterpolator>>()
                .single(b)
                .is_ok_and(selected)
    });
    let traffic = game.a.wire.lock().expect("traffic");
    assert_eq!(traffic.model_requests, 1);
    assert!(traffic.model_chunks >= 2);
    let traffic = game.b.wire.lock().expect("traffic");
    assert_eq!((traffic.model_requests, traffic.model_chunks), (0, 0));
    assert_eq!(std::fs::read(cold).expect("published archive"), bytes);
    assert!(
        game.a
            .client
            .app
            .world()
            .resource::<AvatarLibrary>()
            .entries()
            .iter()
            .any(|entry| entry.id == "visitor.zip" && entry.meta.is_ok())
    );
}

impl Peer {
    /// Finds one wearer's animated body without depending on rig creation order.
    fn body(&mut self, id: &PlayerId) -> Option<Entity> {
        let w = self.client.app.world_mut();
        let wearer = w
            .query::<(Entity, &voxel_player::PlayerIdentity)>()
            .iter(w)
            .find(|(_, p)| &p.0 == id)?
            .0;
        w.query_filtered::<(Entity, &ChildOf), With<voxel_avatar::AvatarRoot>>()
            .iter(w)
            .find(|(_, parent)| parent.parent() == wearer)
            .map(|(entity, _)| entity)
    }
}

/// A local roulette selection, form edit, swing and equipped items reach running and newly joined rigs.
#[test]
fn public_actions_reach_live_and_late_client_rigs() {
    use voxel_avatar::{AvatarRoot, ExtraLock};
    use voxel_inventory::{ContainerOp, ContainerSlot, ItemStack, OFFHAND};
    use voxel_player::{HandSwing, Inventory, RemoteContainerAction};
    let listener = QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("bind");
    let addr = listener.local_addr();
    let mut server = ServerConfig::builder()
        .seed(4)
        .world_name("Avatars".into())
        .view_radius(1)
        .build()
        .into_app(Client::rules(), ServerTransport::Dedicated(listener))
        .expect("authority");
    server.insert_resource(TimeUpdateStrategy::ManualDuration(STEP));
    let mut game = Game {
        server,
        a: Peer::configured(addr, 4, true, None),
        b: Peer::configured(addr, 17, true, None),
    };
    let id = game
        .a
        .client
        .app
        .world()
        .resource::<LocalIdentity>()
        .0
        .clone();
    game.until(|g| g.a.body(&id).is_some() && g.b.body(&id).is_some());
    let body = game.a.body(&id).expect("actor rig");
    let world = game.a.client.app.world_mut();
    let wearer = world.get::<ChildOf>(body).expect("owner").parent();
    world.entity_mut(wearer).insert(ExtraLock(true));
    assert!(
        world
            .get_mut::<AvatarRoot>(body)
            .expect("body")
            .animator_mut()
            .play_extra("extra6")
    );
    let now = world.resource::<Time<Virtual>>().elapsed();
    world
        .get_mut::<HandSwing>(wearer)
        .expect("swing")
        .replay(now);
    const BOW: &str = "v.roaming.red_bow_headdress";
    world
        .resource_mut::<voxel_ui::GameSettings>()
        .avatar
        .configs
        .entry("default".into())
        .or_default()
        .insert(BOW.into(), 1.);
    game.until(|g| {
        let world = g.b.client.app.world_mut();
        let now = world.resource::<Time<Virtual>>().elapsed();
        world
            .query_filtered::<&HandSwing, With<RemoteInterpolator>>()
            .single(world)
            .is_ok_and(|s| s.phase(now).is_some())
    });
    let state = game.state("stone");
    game.equip(state, 2);
    // Keep the other contender outside pickup range regardless of connection order.
    let guest = game
        .b
        .client
        .app
        .world()
        .resource::<LocalIdentity>()
        .0
        .clone();
    let away = game.authority() + Vec3::X * 8.;
    game.position(&guest, away);
    let w = game.server.world_mut();
    let actor = w
        .query::<&ServerPlayer>()
        .iter(w)
        .find(|p| p.id == id)
        .expect("actor");
    let off = actor.inventory.stack(0).expect("stone");
    let feet = actor.motion.position;
    let coal = w
        .resource::<Items>()
        .0
        .by_name(&"horizon:coal".parse().expect("name"))
        .expect("coal");
    let main = ItemStack::new(coal, 1);
    w.spawn(
        voxel_world::DroppedItem::new(main, feet + Vec3::Y, Vec3::ZERO)
            .expect("drop"),
    );
    game.until(|g| g.a.count() == 3);
    let w = game.a.client.app.world_mut();
    for request in [
        RemoteContainerAction::OpenInventory,
        RemoteContainerAction::Action {
            op: ContainerOp::Click(ContainerSlot::Player(0)),
        },
        RemoteContainerAction::Action {
            op: ContainerOp::Click(ContainerSlot::Player(OFFHAND as u8)),
        },
        RemoteContainerAction::Close,
    ] {
        w.write_message(request);
    }
    w.write_message(RemoteBlockAction::SelectHotbar { slot: 1 });
    let sees = |peer: &mut Peer| {
        let Some(body) = peer.body(&id) else {
            return false;
        };
        let w = peer.client.app.world();
        let player = w.get::<ChildOf>(body).expect("owner").parent();
        let rig = w.get::<AvatarRoot>(body).expect("rig");
        w.get::<ExtraLock>(player) == Some(&ExtraLock(true))
            && rig.animator().extra_playing() == Some("extra6")
            && rig.animator().variable(BOW) == Some(1.)
            && w.get::<Inventory>(player).is_some_and(|i| {
                i.stack(0) == Some(main) && i.stack(OFFHAND) == Some(off)
            })
    };
    game.until(|g| sees(&mut g.b));
    let mut late = Peer::configured(addr, 34, true, None);
    game.until(|_| {
        late.client.app.update();
        sees(&mut late)
    });
}

impl Peer {
    /// Observe rendered feet and public action, never the server's simulation record.
    fn heron(&mut self) -> Option<(Vec3, voxel_core::AnimalAction)> {
        let world = self.client.app.world_mut();
        world
            .query::<(
                &voxel_player::AnimalTarget,
                &voxel_player::AnimalMotion,
                &Transform,
                &Visibility,
            )>()
            .iter(world)
            .find(|(target, _, _, v)| {
                target.kind == voxel_core::AnimalKind::Reedheron
                    && **v != Visibility::Hidden
            })
            .map(|(_, motion, transform, _)| {
                (transform.translation, motion.action)
            })
    }
}

/// Lead through an actual gate and use a Bevy mouse edge with two impaired QUIC clients.
#[test]
fn wildlife_leading_and_feeding_converge_under_packet_loss() {
    use voxel_core::AnimalAction;
    use voxel_world::{Level, WorldSave};
    let rules = Client::rules();
    let folder =
        std::env::temp_dir().join(format!("vh-heron-{:x}", fastrand::u128(..)));
    let level = Level::builder().name("Heron".into()).seed(4).build();
    let mut save =
        WorldSave::create(folder.clone(), &level, Arc::clone(&rules.blocks.0))
            .unwrap();
    let data = serde_json::json!({
        "chests":[],"furnaces":[],"fluid_ticks":[],"drops":[],
        "animals":[{"home":[0,0],"slot":0,"kind":"reedheron","position":[3.5,240.,4.5],
            "yaw":0.,"last_safe":[3.5,240.,4.5],"roam_center":[3.5,240.,4.5],"retained":false,"feed_cooldown":0}]
    });
    save.commit_checkpoint(
        &level,
        &serde_json::to_vec(&data).unwrap(),
        &Default::default(),
    )
    .unwrap();
    drop(save);
    let save =
        WorldSave::open(folder.clone(), Arc::clone(&rules.blocks.0)).unwrap();
    let mut game = Game::with_wildlife(Some(save));
    for peer in [&game.a, &game.b] {
        let mut link = peer.wire.lock().unwrap();
        link.up.loss_percent = 5;
        link.down.loss_percent = 5;
    }
    game.until(|g| {
        g.a.count() == 1 && g.a.heron().is_some() && g.b.heron().is_some()
    });
    let gate = rules
        .blocks
        .0
        .state_by_name("oak_fence_gate[facing=east,open=true]")
        .unwrap();
    let stone = game.state("stone");
    let slab = game.state("stone_slab");
    game.server
        .world_mut()
        .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
            for z in [3, 5, 6] {
                for y in [240, 241] {
                    edit.set_block(IVec3::new(9, y, z), stone).unwrap();
                }
            }
            edit.set_block(IVec3::new(9, 240, 4), gate).unwrap();
            edit.set_block(IVec3::new(8, 240, 4), slab).unwrap();
        })
        .unwrap();
    game.until(|g| g.a.observed(IVec3::new(9, 240, 4), gate));
    game.a
        .client
        .app
        .world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyD);
    for _ in 0..78 {
        game.step();
    }
    game.a
        .client
        .app
        .world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .release_all();
    for _ in 0..80 {
        game.step();
    }
    let feet = game.a.client.feet();
    let (bird, action) = game.a.heron().expect("actor sees heron");
    let (remote, _) = game.b.heron().expect("observer sees same heron");
    assert!(
        bird.x > 10. && feet.distance(bird) < 2.6,
        "{bird} {feet} {action:?}"
    );
    assert!(remote.distance(bird) < 0.5);
    assert_eq!(game.a.count(), 1);
    let heron_aim_y = voxel_core::AnimalKind::Reedheron.size().y * 0.55;
    let aim = bird + Vec3::Y * heron_aim_y - (feet + Vec3::Y * 1.62);
    let world = game.a.client.app.world_mut();
    let mut look = world
        .query_filtered::<&mut voxel_player::Look, With<LocalPlayer>>()
        .single_mut(world)
        .unwrap();
    look.yaw = (-aim.x).atan2(-aim.z);
    look.pitch = aim.normalize().y.asin();
    for _ in 0..18 {
        game.step();
    }
    for state in [
        bevy::input::ButtonState::Pressed,
        bevy::input::ButtonState::Released,
    ] {
        game.a.client.app.world_mut().write_message(
            bevy::input::mouse::MouseButtonInput {
                button: MouseButton::Right,
                state,
                window: Entity::PLACEHOLDER,
            },
        );
        game.step();
    }
    let mut ate = [false; 2];
    for _ in 0..55 {
        game.step();
        for (i, peer) in [&mut game.a, &mut game.b].into_iter().enumerate() {
            ate[i] |= peer
                .heron()
                .is_some_and(|(_, action)| action == AnimalAction::Eat);
        }
    }
    assert_eq!(ate, [true, true]);
    assert_eq!(game.a.count(), 0);
    assert_eq!(game.b.count(), 0);
    for peer in [&game.a, &game.b] {
        let link = peer.wire.lock().unwrap();
        assert_eq!(link.meals, 1);
        assert!(link.pickups.is_empty() && link.acks.is_empty());
        assert!(link.down.dropped > 0);
    }
    drop(game);
    std::fs::remove_dir_all(folder).unwrap();
}
