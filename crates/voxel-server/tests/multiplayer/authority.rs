//! Wire-level authority checks using a manually advanced server clock.

// Use the same bounded simulation on both peers.
use super::*;
use bevy::time::TimeUpdateStrategy;
use voxel_block::{BlockId, Face};
use voxel_core::DayTime;
use voxel_physics::{PLAYER_FIXED_DT, PlayerMotion};
use voxel_world::DroppedItem;

// Share the real two-peer harness with natural terrain fixtures.
pub(super) struct Simulation {
    pub(super) app: App,
    pub(super) host: Client<LocalClient>,
    pub(super) guest: Client<QuicClient>,
}

impl<C: NetClient> Client<C> {
    /// Read the acknowledgement on the issuing transport when two miners share a target.
    #[track_caller]
    pub(super) fn expect_action(
        &mut self,
        app: &mut App,
        request: ControlC2S,
        destination: IVec3,
        expected: bool,
    ) {
        self.io.send_control(request).expect("action");
        let event = self.take(
            || app.update(),
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::BlockActionAck { .. })
                )
            },
        );
        assert!(
            matches!(event, ClientEvent::Control(ControlS2C::BlockActionAck {cell,accepted})
                if cell == destination.to_array() && accepted == expected),
            "{event:?}"
        );
    }
}

impl Simulation {
    const CELL: IVec3 = IVec3::new(5, 240, 4);

    /// Starts two real transports and waits for both to install the same chunk.
    fn new() -> Self {
        Self::with_save(None)
    }

    /// Uses the same authoritative clients and terrain fixture for persistent worlds.
    fn with_save(folder: Option<&Path>) -> Self {
        let rules = fixture_rules();
        let mut settings = config();
        if let Some(folder) = folder {
            // Appearance recovery fixtures install their own catalog beside the checkpoint.
            settings.models_dir = folder
                .join("models")
                .is_dir()
                .then(|| folder.join("models"));
            // Reopen published generations for crash recovery tests using fresh transports.
            settings.save = Some(if folder.join("checkpoint.json").exists() {
                voxel_world::WorldSave::open(
                    folder.into(),
                    std::sync::Arc::clone(&rules.blocks.0),
                )
                .expect("open")
            } else {
                voxel_world::WorldSave::create(
                    folder.into(),
                    &voxel_world::Level::builder()
                        .name("Recovery".into())
                        .seed(0)
                        .build(),
                    std::sync::Arc::clone(&rules.blocks.0),
                )
                .expect("create")
            });
        }
        let mut sim = Self::connect(rules, settings, Self::CELL);
        sim.locate("actor", [3.5, 240., 4.5]);
        sim.locate("observer", [9.5, 240., 4.5]);
        sim
    }

    /// Admit both peers against the supplied world's actual spawn column.
    pub(super) fn connect(
        rules: ContentRules,
        settings: ServerConfig,
        at: IVec3,
    ) -> Self {
        // A damaged spawn column must be testable before either baseline is ready.
        let mut sim = Self::start(rules, settings);
        let (chunk, _) = ChunkPos::from_world(at);
        let baseline =
            |event: &ClientEvent| baseline_at(event, chunk).is_some();
        sim.host.take(|| sim.app.update(), baseline);
        sim.guest.take(|| sim.app.update(), baseline);
        sim
    }

    /// Open the writer and queue both handshakes before the first terrain read.
    pub(super) fn start(rules: ContentRules, settings: ServerConfig) -> Self {
        let fingerprint = digest(&rules);
        let (local, client) = local_pair(2048);
        let listener = QuicServer::bind(loopback()).expect("listener");
        let address = listener.local_addr();
        let mut mux = ServerMux::new(local);
        mux.attach_quic(listener).expect("attach listener");
        let mut app = settings
            .into_app(rules, ServerTransport::Integrated(mux))
            .expect("server");
        app.insert_resource(TimeUpdateStrategy::ManualDuration(DayTime::TICK));
        let host = Client::hello(client, "actor", fingerprint);
        let guest = Client::hello(
            QuicClient::connect(address).expect("guest"),
            "observer",
            fingerprint,
        );
        Self { app, host, guest }
    }

    /// Stages a grounded authoritative player without exposing test teleports on the wire.
    fn locate(&mut self, id: &str, position: [f32; 3]) {
        let position = Vec3::from_array(position);
        let floor = position.floor().as_ivec3() - IVec3::Y;
        let stone = self.state("stone");
        self.app
            .world_mut()
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                terrain.set_block(floor, stone)
            })
            .expect("edit system")
            .expect("floor");
        let world = self.app.world_mut();
        let (mut player, mut anchor) = world
            .query::<(&mut voxel_server::ServerPlayer, &mut Transform)>()
            .iter_mut(world)
            .find(|(p, _)| p.id.as_str() == id)
            .expect("online player");
        player.motion.position = position;
        player.motion.velocity = Vec3::ZERO;
        anchor.translation = position;
    }

    /// Seeds only the actor's authoritative bag so placement still exercises ownership checks.
    fn equip(&mut self, state: BlockId, count: u8) {
        let world = self.app.world_mut();
        // A sprite species is an inventory identity, but a stone fixture still needs
        // the placeable stone itself rather than its cobblestone harvest.
        let blocks = &world.resource::<voxel_assets::Blocks>().0;
        let items = &world.resource::<voxel_assets::Items>().0;
        let item = if blocks.block_of(state).sprite_variants().is_some() {
            items.block_drop(state)
        } else {
            items.block_item(blocks.state(state).block)
        }
        .expect("block item");
        let mut player = world
            .query::<&mut voxel_server::ServerPlayer>()
            .iter_mut(world)
            .find(|p| p.id.as_str() == "actor")
            .expect("actor");
        player.inventory = [(0, voxel_inventory::ItemStack::new(item, count))]
            .into_iter()
            .collect();
    }

    /// Looks up a real block state in the loaded pack.
    fn state(&self, name: &str) -> BlockId {
        let registry = &self.app.world().resource::<voxel_assets::Blocks>().0;
        registry
            .default_state(registry.block_by_name(name).expect("pack block"))
    }

    /// Submits a reliable interaction and checks the returned placement or mining cell.
    #[track_caller]
    fn action(&mut self, request: ControlC2S, expected: bool) {
        self.host
            .expect_action(&mut self.app, request, Self::CELL, expected);
    }

    /// Keep the same enclosed source in the replication and concurrent harvest scenarios.
    fn seagrass_pool(&mut self) -> BlockId {
        let cell = Self::CELL;
        let water = self.state("water");
        let sand = self.state("sand");
        let plant = self
            .app
            .world()
            .resource::<voxel_assets::Blocks>()
            .0
            .state_by_name("veloren_flora[source_sprite=Seagrass]")
            .expect("seagrass");
        self.app
            .world_mut()
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                for face in [
                    Face::Down,
                    Face::West,
                    Face::South,
                    Face::North,
                    Face::East,
                ] {
                    terrain
                        .set_block(cell + face.normal(), sand)
                        .expect("pool wall");
                }
                terrain.set_block(cell, water).expect("source");
                terrain.plant_overlay(cell, plant).expect("initial plant");
            })
            .expect("create pool");
        self.delta(cell, water);
        plant
    }

    /// Builds a placement onto a replaceable cell using the wire face numbering.
    fn place(&mut self, id: BlockId, accepted: bool) {
        self.action(
            ControlC2S::PlaceBlock {
                target_cell: Self::CELL.to_array(),
                face: Face::Up.index() as u8,
                hit_point: [0.5; 3],
                look_dir: [1., 0., 0.],
                block_state: id.0,
                sneaking: false,
            },
            accepted,
        );
    }

    /// Requires the exact cell edit on both independent bulk streams.
    pub(super) fn delta(&mut self, cell: IVec3, state: BlockId) {
        let (pos, local) = ChunkPos::from_world(cell);
        let matches = |event: &ClientEvent| matches!(event, ClientEvent::Stream(StreamS2C::ChunkDelta(d)) if d.pos == pos.0.to_array() && d.edits.contains(&(local.index() as u16,voxel_chunk::CellEdit::Set(state))) && d.new_rev == d.base_rev + 1);
        self.host.take(|| self.app.update(), matches);
        self.guest.take(|| self.app.update(), matches);
    }

    /// Advances exactly the given number of 30 Hz simulation steps.
    pub(super) fn advance(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.app.update();
        }
    }
}

/// Redundant and reordered batches execute one input per tick, including after a missing packet.
#[test]
fn redundant_input_and_snapshot_cadences() {
    let mut sim = Simulation::new();
    let stone = sim.state("stone");
    sim.app
        .world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            for x in 2..12 {
                terrain
                    .set_block(IVec3::new(x, 239, 4), stone)
                    .expect("floor");
            }
        })
        .expect("install floor");
    let frame = |seq| {
        PlayerInputFrame::builder()
            .seq(InputSeq(seq))
            .wish([127, 0])
            .flags(0)
            .yaw(0.)
            .pitch(0.25)
            .build()
    };
    // The first packet is lost. Later packets repeat its frames and an older copy arrives last.
    for window in [1..=6, 4..=11, 1..=4, 9..=16] {
        sim.host
            .io
            .send_datagram(DatagramC2S::InputBatch {
                frames: window.map(frame).collect(),
            })
            .expect("inputs");
    }
    sim.advance(1);
    sim.host.io.poll_events(&mut sim.host.inbox);
    sim.host.inbox.clear();
    let day = sim.app.world().resource::<DayTime>().ticks;
    sim.advance(DayTime::TPS as usize);
    sim.host.io.poll_events(&mut sim.host.inbox);
    let poses: Vec<_> = sim
        .host
        .inbox
        .iter()
        .filter_map(|ev| {
            let ClientEvent::Datagram(DatagramS2C::WorldSnapshot {
                server_tick,
                players,
            }) = ev
            else {
                return None;
            };
            Some((
                server_tick.0,
                players.iter().find(|p| p.player_id.as_str() == "actor")?,
            ))
        })
        .collect();
    assert_eq!(poses.len(), DayTime::TPS as usize);
    assert_eq!(
        sim.app.world().resource::<DayTime>().ticks - day,
        u64::from(DayTime::TPS)
    );
    let (first_tick, first) = poses[0];
    for &(tick, pose) in &poses {
        assert_eq!(
            u64::from(pose.last_acked_seq.0),
            (u64::from(first.last_acked_seq.0) + tick - first_tick).min(16)
        );
        assert!(pose.on_ground && !pose.in_water);
        assert_eq!(pose.pitch.to_bits(), 0.25f32.to_bits());
        if pose.last_acked_seq.0 < 16 {
            assert!(pose.position[0] > 3.5 && pose.velocity[0] > 0.);
        }
    }
    assert!(poses.windows(2).all(|p| p[1].0 - p[0].0 == 1));
    let (_, last) = poses.last().expect("last snapshot");
    assert_eq!(last.last_acked_seq, InputSeq(16));
    assert_eq!(last.velocity, [0.; 3]);
    // At most sixteen steps at full walking speed, plus the short braking distance.
    assert!(
        last.position[0]
            < 3.5 + 22. * PLAYER_FIXED_DT * PlayerMotion::WALK_SPEED
    );
}

/// Mining uses server time and placement rejects both another player's body and a dropped stack.
#[test]
fn timed_mining_and_occupied_placement() {
    let mut sim = Simulation::new();
    let id = sim.state("dirt");
    sim.place(id, false);
    sim.equip(id, 1);
    sim.locate("observer", [5.5, 240., 4.5]);
    sim.place(id, false);
    sim.locate("observer", [10.5, 240., 4.5]);
    let item = sim
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .iter()
        .next()
        .expect("item")
        .item;
    let stack =
        DroppedItem::mined(item, Simulation::CELL, Face::Up).expect("stack");
    let entity = sim.app.world_mut().spawn(stack).id();
    sim.place(id, false);
    sim.app.world_mut().despawn(entity);
    sim.place(id, true);
    sim.delta(Simulation::CELL, id);
    let cell = Simulation::CELL.to_array();
    let start = ControlC2S::StartMining {
        cell,
        expected_state: id.0,
        tool_slot: 0,
    };
    let finish = ControlC2S::FinishMining {
        cell,
        expected_state: id.0,
    };
    sim.action(start.clone(), true);
    sim.action(finish.clone(), false);
    sim.host
        .io
        .send_control(ControlC2S::CancelMining)
        .expect("cancel");
    sim.advance(128);
    sim.action(finish.clone(), false);
    sim.action(start, true);
    sim.advance(128);
    sim.action(finish, true);
    sim.delta(Simulation::CELL, BlockId::AIR);
    let spawned = |event: &ClientEvent| matches!(event, ClientEvent::Control(ControlS2C::DropSpawned {position,..}) if position[0] > 5. && position[0] < 6.);
    // A previous occupancy fixture also spawned one stack; match the live entity's identity.
    let world = sim.app.world_mut();
    let live = world
        .query::<&voxel_server::ReplicatedDrop>()
        .single(world)
        .expect("mined entity")
        .0;
    let visible = |e: &ClientEvent| {
        spawned(e)
            && matches!(e,ClientEvent::Control(ControlS2C::DropSpawned{id,stack,..}) if *id==live && stack.count==1)
    };
    sim.host.take(|| sim.app.update(), visible);
    sim.guest.take(|| sim.app.update(), visible);
    sim.locate("actor", [5.5, 240., 4.5]);
    sim.locate("observer", [5.5, 240., 4.5]);
    let gone = |e: &ClientEvent| matches!(e,ClientEvent::Control(ControlS2C::DropDespawned{id}) if *id==live);
    sim.host.take(|| sim.app.update(), gone);
    sim.guest.take(|| sim.app.update(), gone);
    let world = sim.app.world_mut();
    for p in world.query::<&voxel_server::ServerPlayer>().iter(world) {
        let total: u32 = p
            .inventory
            .as_ref()
            .iter()
            .flatten()
            .map(|s| u32::from(s.count))
            .sum();
        assert_eq!(
            total,
            u32::from(p.id.as_str() == "actor"),
            "lowest connection wins exactly one item"
        );
    }
    assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 0);
}

/// Water waits eight fixed steps, day sync uses simulated time and resync targets one peer.
#[test]
fn fluid_daytime_and_chunk_resync() {
    use voxel_world::{ReadVoxels, VoxelReader};
    let mut sim = Simulation::new();
    let water = sim.state("water");
    sim.equip(water, 1);
    sim.place(water, true);
    let below = Simulation::CELL - IVec3::Y;
    let read = move |terrain: VoxelReader<'_, '_>| {
        terrain.block(below).expect("loaded")
    };
    sim.advance(7);
    assert_eq!(
        sim.app.world_mut().run_system_once(read).expect("read"),
        BlockId::AIR
    );
    sim.advance(1);
    let flowing = sim.app.world_mut().run_system_once(read).expect("read");
    assert!(
        sim.app
            .world()
            .resource::<voxel_assets::Blocks>()
            .0
            .state(flowing)
            .fluid
            .is_some()
    );
    sim.delta(Simulation::CELL, water);
    sim.delta(below, flowing);
    let sync = |e: &ClientEvent| matches!(e,ClientEvent::Control(ControlS2C::DayTimeSync {ticks, advance:true}) if *ticks>=20);
    sim.host.take(|| sim.app.update(), sync);
    sim.guest.take(|| sim.app.update(), sync);
    let (chunk, local) = ChunkPos::from_world(Simulation::CELL);
    let pos = chunk.0.to_array();
    let welcome = sim.host.take(
        || {},
        |e| matches!(e, ClientEvent::Control(ControlS2C::Welcome { .. })),
    );
    let ClientEvent::Control(ControlS2C::Welcome {
        chunk_epoch: epoch, ..
    }) = welcome
    else {
        unreachable!()
    };
    let baseline = |e: &ClientEvent| baseline_at(e, chunk).is_some();
    sim.host
        .io
        .send_control(ControlC2S::RequestChunkResync {
            epoch: ChunkEpoch(epoch.0.wrapping_add(1)),
            pos,
        })
        .expect("old epoch");
    sim.advance(16);
    sim.host.io.poll_events(&mut sim.host.inbox);
    assert!(!sim.host.inbox.iter().any(baseline));
    sim.host
        .io
        .send_control(ControlC2S::RequestChunkResync { epoch, pos })
        .expect("resync");
    let event = sim.host.take(|| sim.app.update(), baseline);
    let (current, _, data) =
        baseline_at(&event, chunk).expect("repaired column");
    assert_eq!(current, epoch);
    assert_eq!(data.get(local), water);
    sim.advance(16);
    sim.host.io.poll_events(&mut sim.host.inbox);
    sim.guest.io.poll_events(&mut sim.guest.inbox);
    assert!(!sim.host.inbox.iter().chain(&sim.guest.inbox).any(baseline));
}

/// Missing terrain freezes acknowledgements; resuming consumes the newest bounded input window.
#[test]
fn missing_feet_chunk_freezes_the_bounded_queue() {
    use voxel_world::{ChunkData, ChunkMap};
    let mut sim = Simulation::new();
    let chunk = ChunkPos::from_world(Simulation::CELL).0;
    let entity = sim.app.world().resource::<ChunkMap>().0[&chunk];
    let data = sim
        .app
        .world_mut()
        .entity_mut(entity)
        .take::<ChunkData>()
        .expect("loaded chunk");
    for batch in 0..5 {
        let frames = (1..=8)
            .map(|n| {
                PlayerInputFrame::builder()
                    .seq(InputSeq(batch * 8 + n))
                    .wish([127, 0])
                    .flags(0)
                    .yaw(0.)
                    .pitch(0.)
                    .build()
            })
            .collect();
        sim.host
            .io
            .send_datagram(DatagramC2S::InputBatch { frames })
            .expect("input");
    }
    sim.advance(10);
    let mut players =
        sim.app.world_mut().query::<&voxel_server::ServerPlayer>();
    let actor = players
        .iter(sim.app.world())
        .find(|p| p.id.as_str() == "actor")
        .expect("player");
    assert_eq!(actor.last_acked_seq, InputSeq(0));
    assert_eq!(actor.motion.position, Vec3::new(3.5, 240., 4.5));
    sim.app.world_mut().entity_mut(entity).insert(data);
    sim.advance(1);
    let actor = players
        .iter(sim.app.world())
        .find(|p| p.id.as_str() == "actor")
        .expect("player");
    assert_eq!(actor.last_acked_seq, InputSeq(9));
}

/// Solid targets require a matching visible face and acknowledge the adjacent destination.
#[test]
fn solid_target_resolves_the_visible_face() {
    let mut sim = Simulation::new();
    let stone = sim.state("stone");
    sim.equip(stone, 1);
    let target = Simulation::CELL + IVec3::X;
    sim.app
        .world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(target, stone)
        })
        .expect("edit")
        .expect("support");
    let eye = Vec3::new(3.5, 241.62, 4.5);
    let aim = target.as_vec3() + Vec3::splat(0.5) - eye;
    let place = |face: Face| ControlC2S::PlaceBlock {
        target_cell: target.to_array(),
        face: face.index() as u8,
        hit_point: [0., 0.5, 0.5],
        look_dir: aim.to_array(),
        block_state: stone.0,
        sneaking: false,
    };
    sim.host
        .io
        .send_control(place(Face::East))
        .expect("wrong face");
    let result = sim.host.take(
        || sim.app.update(),
        |e| {
            matches!(e, ClientEvent::Control(ControlS2C::BlockActionAck { .. }))
        },
    );
    assert!(matches!(
        result,
        ClientEvent::Control(ControlS2C::BlockActionAck {
            accepted: false,
            ..
        })
    ));
    sim.action(place(Face::West), true);
    sim.delta(Simulation::CELL, stone);
}

/// Recasting a side hit must override a forged sub-cell height on both sides of the midpoint.
#[test]
fn authoritative_slab_uses_ray_height_and_rejects_the_wrong_half() {
    let mut sim = Simulation::new();
    let stone = sim.state("stone");
    let slab = sim.state("stone_slab");
    let upper = sim
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .with_property(slab, "half", "top")
        .unwrap();
    let side = Simulation::CELL + IVec3::X;
    sim.app
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(side, stone).unwrap();
        })
        .unwrap();
    sim.equip(slab, 3);
    for (height, good, bad) in
        [(0.76, upper, slab), (0.5, slab, upper), (0.24, slab, upper)]
    {
        let point = side.as_vec3() + Vec3::new(0., height, 0.5);
        let ray = point - Vec3::new(3.5, 241.62, 4.5);
        let packet = |id: BlockId| ControlC2S::PlaceBlock {
            target_cell: side.to_array(),
            face: Face::West.index() as u8,
            hit_point: (point + Vec3::Y * (1. - 2. * height)).to_array(),
            look_dir: ray.to_array(),
            block_state: id.0,
            sneaking: false,
        };
        sim.host.io.send_control(packet(bad)).expect("forged half");
        let rejected = sim.host.take(
            || sim.app.update(),
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::BlockActionAck { .. })
                )
            },
        );
        assert!(matches!(
            rejected,
            ClientEvent::Control(ControlS2C::BlockActionAck {
                accepted: false,
                ..
            })
        ));
        sim.action(packet(good), true);
        sim.delta(Simulation::CELL, good);
        sim.app
            .world_mut()
            .run_system_once(|mut world: VoxelWorld<'_, '_>| {
                world.set_block(Simulation::CELL, BlockId::AIR).unwrap();
            })
            .unwrap();
    }
}

/// Only the yaw-derived, closed or unlit state is accepted. Rejections do not spend the stack.
#[test]
fn authority_rebuilds_furnace_decor_and_log_poses() {
    let mut sim = Simulation::new();
    let blocks = std::sync::Arc::clone(
        &sim.app.world().resource::<voxel_assets::Blocks>().0,
    );
    let floor = sim.state("stone");
    sim.app
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(Simulation::CELL - IVec3::Y, floor).unwrap();
        })
        .unwrap();
    for (source, illegal, legal) in [
        (
            "furnace",
            "furnace[facing=south,lit=true]",
            "furnace[facing=south,lit=false]",
        ),
        (
            "furnace",
            "furnace[facing=north,lit=false]",
            "furnace[facing=south,lit=false]",
        ),
        (
            "veloren_decor[source_sprite=ChairWoodWoodland]",
            "veloren_decor[source_sprite=ChairWoodWoodland,facing=east]",
            "veloren_decor[source_sprite=ChairWoodWoodland,facing=south]",
        ),
        ("oak_log", "oak_log[axis=natural]", "oak_log[axis=y]"),
        (
            "oak_leaves",
            "oak_leaves[frosted=true]",
            "oak_leaves[frosted=false]",
        ),
        (
            "oak_fence_gate",
            "oak_fence_gate[facing=north,open=true]",
            "oak_fence_gate[facing=north,open=false]",
        ),
    ] {
        let [base, bad, good] = [source, illegal, legal]
            .map(|name| blocks.state_by_name(name).expect(name));
        sim.equip(base, 1);
        sim.place(bad, false);
        sim.place(good, true);
        sim.delta(Simulation::CELL, good);
        sim.app
            .world_mut()
            .run_system_once(|mut world: VoxelWorld<'_, '_>| {
                world.set_block(Simulation::CELL, BlockId::AIR).unwrap();
            })
            .unwrap();
    }
}

/// The underwater cover is replicated as a single typed operation, survives a
/// checkpoint and drops once if support is removed after reconnecting.
#[test]
fn replanted_seagrass_survives_both_transports_and_a_restart() {
    use voxel_chunk::CellEdit;
    use voxel_world::{ReadVoxels, SaveWorld};
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("voxel-replant-{}", std::process::id())),
    );
    let mut sim = Simulation::with_save(Some(&folder.0));
    let plant = sim
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .state_by_name("veloren_flora[source_sprite=Seagrass]")
        .unwrap();
    let water = sim.state("water");
    let floor = sim.state("stone");
    let cell = Simulation::CELL;
    let (pos, local) = ChunkPos::from_world(cell);
    sim.app
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            // Contain the source so a real fluid tick cannot flood the test player's body.
            for direction in
                [Face::Down, Face::West, Face::South, Face::North, Face::East]
            {
                world.set_block(cell + direction.normal(), floor).unwrap();
            }
            world.set_block(cell, water).unwrap();
        })
        .unwrap();
    sim.delta(cell, water);
    // A top-down ray reaches the bottom through the non-selectable water.
    sim.locate("actor", [4.5, 241., 4.5]);
    let ray =
        cell.as_vec3() + Vec3::new(0.5, 0., 0.5) - Vec3::new(4.5, 242.62, 4.5);
    let request = |id: BlockId| ControlC2S::PlaceBlock {
        target_cell: (cell - IVec3::Y).to_array(),
        face: Face::Up.index() as u8,
        hit_point: [0.; 3],
        look_dir: ray.to_array(),
        block_state: id.0,
        sneaking: false,
    };
    // All clicks share the same valid ray. Only the explicit species marker
    // permits an edit, including when a client asks to place a solid block.
    for unmarked in [floor, sim.state("stone_slab"), sim.state("fern")] {
        sim.equip(unmarked, 1);
        sim.host.io.send_control(request(unmarked)).unwrap();
        let rejected = sim.host.take(
            || sim.app.update(),
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::BlockActionAck { .. })
                )
            },
        );
        assert!(matches!(
            rejected,
            ClientEvent::Control(ControlS2C::BlockActionAck {
                accepted: false,
                ..
            })
        ));
        let world = sim.app.world_mut();
        let actor = world
            .query::<&voxel_server::ServerPlayer>()
            .iter(world)
            .find(|p| p.id.as_str() == "actor")
            .unwrap();
        assert_eq!(actor.inventory.stack(0).unwrap().count, 1);
        world
            .run_system_once(move |terrain: VoxelWorld<'_, '_>| {
                assert_eq!(terrain.block(cell), Some(water));
                assert_eq!(terrain.view().overlay(cell), None);
            })
            .unwrap();
    }
    sim.equip(plant, 2);
    sim.action(request(plant), true);
    let index = local.index() as u16;
    let installed = |e: &ClientEvent| {
        matches!(e,ClientEvent::Stream(StreamS2C::ChunkDelta(d))
        if d.pos==pos.0.to_array() && d.new_rev==d.base_rev+1 && d.edits==[(index,CellEdit::SetOverlay(plant))])
    };
    sim.host.take(|| sim.app.update(), installed);
    sim.guest.take(|| sim.app.update(), installed);
    sim.host.io.send_control(request(plant)).unwrap();
    let duplicate = sim.host.take(
        || sim.app.update(),
        |e| {
            matches!(e, ClientEvent::Control(ControlS2C::BlockActionAck { .. }))
        },
    );
    assert!(matches!(
        duplicate,
        ClientEvent::Control(ControlS2C::BlockActionAck {
            accepted: false,
            ..
        })
    ));
    sim.app.world_mut().trigger(SaveWorld { wait: true });
    sim.app.world_mut().flush();
    drop(sim);
    let mut restarted = Simulation::with_save(Some(&folder.0));
    let world = restarted.app.world_mut();
    let item = world
        .resource::<voxel_assets::Items>()
        .0
        .block_drop(plant)
        .unwrap();
    let actor = world
        .query::<&voxel_server::ServerPlayer>()
        .iter(world)
        .find(|p| p.id.as_str() == "actor")
        .unwrap();
    assert_eq!(
        actor.inventory.stack(0),
        Some(voxel_inventory::ItemStack::new(item, 1))
    );
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(terrain.block(cell), Some(water));
            assert_eq!(terrain.view().overlay(cell), Some(plant));
            terrain.set_block(cell - IVec3::Y, BlockId::AIR).unwrap();
            assert_eq!(terrain.block(cell), Some(water));
            assert_eq!(terrain.view().overlay(cell), None);
        })
        .unwrap();
    let removed = |e: &ClientEvent| {
        matches!(e,ClientEvent::Stream(StreamS2C::ChunkDelta(d))
        if d.pos==pos.0.to_array() && d.edits.contains(&(index,CellEdit::RemoveOverlay)))
    };
    restarted.host.take(|| restarted.app.update(), removed);
    restarted.guest.take(|| restarted.app.update(), removed);
    let world = restarted.app.world_mut();
    assert_eq!(
        world
            .query::<&DroppedItem>()
            .iter(world)
            .filter(|d| d.stack().item == item)
            .count(),
        1
    );
}

/// Mining an occupied water cell must authorize the actual species and replicate only its removal.
#[test]
fn underwater_harvest_replicates_one_drop_and_preserves_the_host_and_floor() {
    use voxel_chunk::CellEdit;
    use voxel_world::ReadVoxels;
    let mut sim = Simulation::new();
    let cell = Simulation::CELL;
    let water = sim.state("water");
    let sand = sim.state("sand");
    let reed = sim.state("reed");
    let plant = sim.seagrass_pool();
    let item = sim
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .by_name(&"veloren_flora/seagrass".parse().unwrap())
        .unwrap();
    let start = |expected: BlockId| ControlC2S::StartMining {
        cell: cell.to_array(),
        expected_state: expected.0,
        tool_slot: 0,
    };
    let finish = || ControlC2S::FinishMining {
        cell: cell.to_array(),
        expected_state: plant.0,
    };
    sim.locate("actor", [13.5, 240., 4.5]);
    sim.action(start(plant), false);
    sim.locate("actor", [2.5, 240., 4.5]);
    sim.action(start(water), false);
    sim.action(start(reed), false);
    // Losing reach retires the timer even when the plant itself did not change.
    sim.action(start(plant), true);
    sim.locate("actor", [13.5, 240., 4.5]);
    sim.action(finish(), false);
    sim.locate("actor", [2.5, 240., 4.5]);
    sim.action(finish(), false);
    sim.action(start(plant), true);
    sim.action(finish(), true);
    sim.action(finish(), false);
    sim.action(start(plant), false);
    let (pos, local) = ChunkPos::from_world(cell);
    let removed = |event: &ClientEvent| {
        matches!(event,
        ClientEvent::Stream(StreamS2C::ChunkDelta(d))
        if d.pos == pos.0.to_array() && d.new_rev == d.base_rev + 1
            && d.edits == [(local.index() as u16, CellEdit::RemoveOverlay)])
    };
    sim.host.take(|| sim.app.update(), removed);
    sim.guest.take(|| sim.app.update(), removed);
    let visible = |event: &ClientEvent| {
        matches!(event,
        ClientEvent::Control(ControlS2C::DropSpawned { stack, .. })
        if stack.item == item.id() && stack.count == 1)
    };
    sim.host.take(|| sim.app.update(), visible);
    sim.guest.take(|| sim.app.update(), visible);
    let world = sim.app.world_mut();
    world
        .run_system_once(move |terrain: VoxelWorld<'_, '_>| {
            assert_eq!(terrain.block(cell), Some(water));
            assert_eq!(terrain.block(cell - IVec3::Y), Some(sand));
            assert_eq!(terrain.view().overlay(cell), None);
        })
        .unwrap();
    assert_eq!(
        world.query::<&DroppedItem>().single(world).unwrap().stack(),
        voxel_inventory::ItemStack::new(item, 1)
    );
}

/// Only a change to the target cell retires another player's pending harvest.
#[test]
fn replanting_the_same_species_invalidates_the_previous_harvest() {
    use voxel_world::ReadVoxels;
    let mut sim = Simulation::new();
    let plant = sim.seagrass_pool();
    let cell = Simulation::CELL;
    sim.locate("observer", [8.5, 240., 4.5]);
    sim.locate("actor", [4.5, 241., 4.5]);
    let start = ControlC2S::StartMining {
        cell: cell.to_array(),
        expected_state: plant.0,
        tool_slot: 0,
    };
    let finish = ControlC2S::FinishMining {
        cell: cell.to_array(),
        expected_state: plant.0,
    };
    // The second player can replant before or after the first stale finish reaches the server.
    for finish_while_empty in [true, false] {
        sim.guest
            .expect_action(&mut sim.app, start.clone(), cell, true);
        sim.action(start.clone(), true);
        sim.action(finish.clone(), true);
        if finish_while_empty {
            sim.guest
                .expect_action(&mut sim.app, finish.clone(), cell, false);
        }
        // Replant through the regular floor click, without restarting the guest's mining session.
        sim.equip(plant, 1);
        sim.action(
            ControlC2S::PlaceBlock {
                target_cell: (cell - IVec3::Y).to_array(),
                face: Face::Up.index() as u8,
                hit_point: [0.; 3],
                look_dir: [1., -2.62, 0.],
                block_state: plant.0,
                sneaking: false,
            },
            true,
        );
        sim.guest
            .expect_action(&mut sim.app, finish.clone(), cell, false);
        sim.app
            .world_mut()
            .run_system_once(move |terrain: VoxelWorld<'_, '_>| {
                assert_eq!(terrain.view().overlay(cell), Some(plant));
            })
            .unwrap();
    }
    // A valid new attempt survives an unrelated edit in the very same chunk.
    sim.guest.expect_action(&mut sim.app, start, cell, true);
    let adjacent = cell + IVec3::Y + IVec3::Z;
    let sand = sim.state("sand");
    sim.equip(sand, 1);
    sim.host.expect_action(
        &mut sim.app,
        ControlC2S::PlaceBlock {
            target_cell: adjacent.to_array(),
            face: Face::Up.index() as u8,
            hit_point: [0.5; 3],
            look_dir: [1., -1., 1.],
            block_state: sand.0,
            sneaking: false,
        },
        adjacent,
        true,
    );
    sim.guest.expect_action(&mut sim.app, finish, cell, true);
}

/// A worn tool in the ninth hotbar slot controls mining time, harvest eligibility and breakage.
#[test]
fn selected_tool_controls_harvest_and_wear() {
    let mut sim = Simulation::new();
    let stone = sim.state("stone");
    let world = sim.app.world_mut();
    let items = &world.resource::<voxel_assets::Items>().0;
    let pick = items
        .by_name(&"horizon:iron_pickaxe".parse().expect("name"))
        .expect("iron pick");
    let cobble = items
        .by_name(&"horizon:cobblestone".parse().expect("name"))
        .expect("drop");
    let max = pick.max_damage().expect("durable");
    let mut stack = voxel_inventory::ItemStack::new(pick, 1);
    stack.components.damage = max - 2;
    world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
        .find(|p| p.id.as_str() == "actor")
        .expect("actor")
        .inventory = [(8, stack)].into_iter().collect();
    let start = ControlC2S::StartMining {
        cell: Simulation::CELL.to_array(),
        expected_state: stone.0,
        tool_slot: 8,
    };
    let finish = ControlC2S::FinishMining {
        cell: Simulation::CELL.to_array(),
        expected_state: stone.0,
    };
    sim.host
        .io
        .send_control(ControlC2S::SelectHotbar { slot: 8 })
        .expect("select");
    sim.host
        .io
        .send_control(ControlC2S::SelectHotbar { slot: 9 })
        .expect("invalid selection");
    for use_number in 1..=2 {
        sim.app
            .world_mut()
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                terrain.set_block(Simulation::CELL, stone)
            })
            .expect("edit")
            .expect("stone");
        sim.action(start.clone(), true);
        sim.action(finish.clone(), false);
        // Half a second is sufficient for an iron pick, but too early for bare hands.
        sim.advance(32);
        sim.action(finish.clone(), true);
        sim.host.take(||sim.app.update(), |event| matches!(event,
            ClientEvent::Control(ControlS2C::InventorySync {hotbar:8,slots,..})
            if if use_number==2 {slots.is_empty()} else {matches!(slots.as_slice(),[(8,wire)] if wire.item==pick.id() && wire.durability==Some(max-1))}
        ));
        sim.guest.take(||sim.app.update(), |event|matches!(event,ClientEvent::Control(ControlS2C::DropSpawned {stack,..}) if stack.item==cobble.id() && stack.count==1));
    }
}

/// Breaking and reinstalling a chest evicts its viewer and preserves spilled contents.
#[test]
fn replaced_chest_rejects_the_previous_viewer() {
    let mut sim = Simulation::new();
    let chest = sim.state("chest");
    let stone = sim.state("stone");
    sim.equip(stone, 1);
    let cell = Simulation::CELL;
    let item = sim
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .by_name(&"horizon:coal".parse().expect("name"))
        .expect("coal");
    let old = sim
        .app
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, chest).expect("install");
            let id = world.open_chest(cell).expect("chest");
            world
                .chest_mut(id)
                .expect("slots")
                .insert(voxel_inventory::ItemStack::new(item, 3));
            id
        })
        .expect("seed chest");
    let open = ControlC2S::OpenContainer {
        cell: cell.to_array(),
    };
    sim.guest.io.send_control(open.clone()).expect("open");
    sim.guest.take(||sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::ContainerOpened {generation,slots,..}) if *generation == old.generation() && slots.len()==1));
    sim.action(
        ControlC2S::StartMining {
            cell: cell.to_array(),
            expected_state: chest.0,
            tool_slot: 0,
        },
        true,
    );
    sim.advance(320);
    sim.action(
        ControlC2S::FinishMining {
            cell: cell.to_array(),
            expected_state: chest.0,
        },
        true,
    );
    sim.guest.take(||sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::ContainerClosed {generation}) if *generation == old.generation()));
    sim.guest.take(||sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::DropSpawned {stack,..}) if stack.item == item.id() && stack.count==3));
    // Allow the drops to fall clear before placing through the normal occupancy check.
    sim.advance(96);
    sim.equip(chest, 1);
    sim.place(chest, true);
    let new = sim
        .app
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            let id = world.open_chest(cell).expect("replacement");
            world
                .chest_mut(id)
                .expect("storage")
                .insert(voxel_inventory::ItemStack::new(item, 1));
            id
        })
        .expect("seed replacement");
    assert_ne!(old, new);
    sim.guest
        .io
        .send_control(ControlC2S::ContainerAction {
            op: ContainerOp::QuickMove(ContainerSlot::Chest(0)),
        })
        .expect("stale action");
    sim.guest.io.send_control(open).expect("explicit reopen");
    sim.guest.take(||sim.app.update(), |e| matches!(e,ClientEvent::Control(ControlS2C::ContainerOpened {generation,slots,..}) if *generation == new.generation() && matches!(slots.as_slice(),[(0,s)] if s.item == item.id() && s.count==1)));
}

/// Both furnace viewers receive live counters and output, then the actor crafts from a private grid.
#[test]
fn live_furnace_and_personal_crafting() {
    let mut sim = Simulation::new();
    let cell = Simulation::CELL;
    let furnace = sim.state("furnace");
    sim.app
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, furnace)
        })
        .expect("terrain")
        .expect("install");
    let w = sim.app.world_mut();
    let items = &w.resource::<voxel_assets::Items>().0;
    let [sand, coal, glass, log, planks] =
        ["sand", "coal", "glass", "oak_log", "oak_planks"].map(|name| {
            items
                .by_name(&format!("horizon:{name}").parse().expect("name"))
                .expect("item")
        });
    w.query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(w)
        .find(|p| p.id.as_str() == "actor")
        .expect("actor")
        .inventory = [sand, coal, log]
        .into_iter()
        .enumerate()
        .map(|(i, item)| (i, voxel_inventory::ItemStack::new(item, 1)))
        .collect();
    let open = ControlC2S::OpenContainer {
        cell: cell.to_array(),
    };
    sim.host.io.send_control(open.clone()).expect("open");
    sim.guest.io.send_control(open).expect("open");
    let opened = |e: &ClientEvent| {
        matches!(
            e,
            ClientEvent::Control(ControlS2C::ContainerOpened {
                kind: ContainerKind::Furnace,
                ..
            })
        )
    };
    sim.host.take(|| sim.app.update(), opened);
    sim.guest.take(|| sim.app.update(), opened);
    for i in 0..2 {
        sim.host
            .io
            .send_control(ControlC2S::ContainerAction {
                op: ContainerOp::QuickMove(ContainerSlot::Player(i)),
            })
            .expect("insert");
    }
    let burning = |e: &ClientEvent| matches!(e,ClientEvent::Control(ControlS2C::ContainerUpdated {furnace:Some(t),..}) if t.burn_remaining>0 && t.cook_progress>0);
    sim.host.take(|| sim.app.update(), burning);
    sim.guest.take(|| sim.app.update(), burning);
    let cooked = |e: &ClientEvent| matches!(e,ClientEvent::Control(ControlS2C::ContainerUpdated {slots,..}) if slots.iter().any(|(i,s)|*i==2 && s.item==glass.id() && s.count==1));
    sim.host.take(|| sim.app.update(), cooked);
    sim.guest.take(|| sim.app.update(), cooked);
    sim.host
        .io
        .send_control(ControlC2S::OpenInventory)
        .expect("inventory");
    for op in [
        ContainerOp::Click(ContainerSlot::Player(2)),
        ContainerOp::Click(ContainerSlot::CraftingGrid(0)),
        ContainerOp::Craft { all: false },
    ] {
        sim.host
            .io
            .send_control(ControlC2S::ContainerAction { op })
            .expect("craft");
    }
    sim.host.take(||sim.app.update(), |e|matches!(e,ClientEvent::Control(ControlS2C::InventorySync{slots,carried:Some(s),..}) if slots.is_empty() && s.item==planks.id() && s.count==4));
    sim.host
        .io
        .send_control(ControlC2S::CloseContainer)
        .expect("close");
    sim.host.take(||sim.app.update(), |e|matches!(e,ClientEvent::Control(ControlS2C::InventorySync{slots,carried:None,..}) if matches!(slots.as_slice(),[(0,s)] if s.item==planks.id() && s.count==4)));
    // Login, quick moves, the furnace and crafting all change inventory without a ground transfer.
    sim.host.io.poll_events(&mut sim.host.inbox);
    assert!(!sim.host.inbox.iter().any(|e| matches!(
        e,
        ClientEvent::Control(ControlS2C::PickupReceipt { .. })
    )));
}

/// Disconnecting with a full bag spills each transient stack once at the player's feet.
#[test]
fn disconnect_spills_private_grid_and_cursor_overflow() {
    use voxel_inventory::ItemStack;
    let mut sim = Simulation::new();
    let w = sim.app.world_mut();
    let items = &w.resource::<voxel_assets::Items>().0;
    let [coal, stone] = ["coal", "stone"].map(|name| {
        items
            .by_name(&format!("horizon:{name}").parse().expect("name"))
            .expect("item")
    });
    w.query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(w)
        .find(|p| p.id.as_str() == "actor")
        .expect("actor")
        .inventory = [(0, ItemStack::new(coal, 4))].into_iter().collect();
    sim.host
        .io
        .send_control(ControlC2S::OpenInventory)
        .expect("inventory");
    for op in [
        ContainerOp::Click(ContainerSlot::Player(0)),
        ContainerOp::Half(ContainerSlot::CraftingGrid(0)),
    ] {
        sim.host
            .io
            .send_control(ControlC2S::ContainerAction { op })
            .expect("move");
    }
    sim.host.take(||sim.app.update(), |e|matches!(e,ClientEvent::Control(ControlS2C::InventorySync{carried:Some(s),..}) if s.count==3));
    // Fill storage while the cursor and grid still contain the original four items.
    let w = sim.app.world_mut();
    w.query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(w)
        .find(|p| p.id.as_str() == "actor")
        .expect("actor")
        .inventory = (0..36)
        .map(|i| (i, ItemStack::new(stone, stone.max_stack_size())))
        .collect();
    sim.host
        .io
        .send_control(ControlC2S::Disconnect {
            reason: "leave table".into(),
        })
        .expect("disconnect");
    sim.guest.take(||sim.app.update(), |e|matches!(e,ClientEvent::Control(ControlS2C::PlayerLeft {player_id}) if player_id.as_str()=="actor"));
    let w = sim.app.world_mut();
    let spilled: u32 = w
        .query::<&DroppedItem>()
        .iter(w)
        .map(DroppedItem::stack)
        .filter(|s| s.item == coal)
        .map(|s| u32::from(s.count))
        .sum();
    assert_eq!(spilled, 4);
}

/// A saved world that is reopened by a completely new app and transport.
pub(super) struct RecoveryFolder(pub(super) PathBuf);

impl Drop for RecoveryFolder {
    /// Removes only the private world created by this test case.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryBoundary {
    BeforePublication,
    AfterPublication,
    Disconnect,
}

impl RecoveryFolder {
    /// Runs the same transfer up to the requested crash or disconnect boundary.
    fn exercise(case: RecoveryBoundary) {
        use voxel_world::SaveWorld;
        let folder =
            Self(std::env::temp_dir().join(format!(
                "voxel-recovery-{}-{case:?}",
                std::process::id()
            )));
        let mut sim = Simulation::with_save(Some(&folder.0));
        let chest = sim.state("chest");
        sim.equip(chest, 1);
        sim.place(chest, true);
        let coal = sim
            .app
            .world()
            .resource::<voxel_assets::Items>()
            .0
            .by_name(&"horizon:coal".parse().expect("name"))
            .expect("coal");
        let actor = Vec3::new(3.5, 240., 4.5);
        let drop = DroppedItem::new(
            voxel_inventory::ItemStack::new(coal, 1),
            actor + Vec3::Y,
            Vec3::ZERO,
        )
        .expect("drop");
        sim.app.world_mut().spawn(drop);
        sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::InventorySync {slots,..}) if slots.iter().any(|(_, s)| s.item == coal.id())));
        let open = ControlC2S::OpenContainer {
            cell: Simulation::CELL.to_array(),
        };
        let transfer = |slot| ControlC2S::ContainerAction {
            op: ContainerOp::QuickMove(slot),
        };
        sim.host.io.send_control(open.clone()).expect("open chest");
        sim.host
            .io
            .send_control(transfer(ContainerSlot::Player(0)))
            .expect("fill chest");
        sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::ContainerUpdated {slots,..}) if matches!(slots.as_slice(), [(0,s)] if s.count == 1 && s.item == coal.id())));
        sim.app.world_mut().resource_mut::<DayTime>().ticks = 12345;
        sim.app.world_mut().resource_mut::<DayTime>().advance = false;
        sim.app.world_mut().trigger(SaveWorld { wait: true });
        sim.app.world_mut().flush();

        if case == RecoveryBoundary::Disconnect {
            // Keep a second kind of item in the chest across a normal disconnect.
            sim.equip(sim.state("stone"), 2);
        }
        sim.host
            .io
            .send_control(open.clone())
            .expect("reopen chest");
        if case == RecoveryBoundary::Disconnect {
            sim.host
                .io
                .send_control(transfer(ContainerSlot::Player(0)))
                .expect("store stone");
        }
        sim.host
            .io
            .send_control(transfer(ContainerSlot::Chest(0)))
            .expect("take coal");
        sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::ContainerUpdated {slots,..}) if slots.iter().all(|(_,s)| s.item != coal.id())));
        sim.host
            .io
            .send_control(ControlC2S::SelectHotbar { slot: 3 })
            .expect("select");
        let selected = sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::InventorySync {hotbar:3, slots,..}) if slots.iter().any(|(_,s)| s.item == coal.id())));
        let expected_spawn = if case == RecoveryBoundary::Disconnect {
            // Move to another supported position before disconnecting.
            let new = [4.5, 240., 4.5];
            sim.locate("actor", new);
            sim.host
                .io
                .send_control(ControlC2S::Disconnect {
                    reason: "done".into(),
                })
                .expect("disconnect");
            sim.guest.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::PlayerLeft {player_id}) if player_id.as_str()=="actor"));
            new
        } else {
            if case == RecoveryBoundary::AfterPublication {
                let ClientEvent::Control(ControlS2C::InventorySync {
                    slots,
                    ..
                }) = selected
                else {
                    unreachable!()
                };
                let (slot, _) = slots
                    .iter()
                    .find(|(_, stack)| stack.item == coal.id())
                    .expect("transferred coal");
                let click = ControlC2S::ContainerAction {
                    op: ContainerOp::Click(ContainerSlot::Player(*slot)),
                };
                sim.host.io.send_control(click).expect("pick up coal");
                sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::InventorySync {carried:Some(s),..}) if s.item == coal.id()));
                sim.host.inbox.clear();
                sim.app.world_mut().trigger(SaveWorld { wait: true });
                sim.app.world_mut().flush();
                // A post-checkpoint chest action proves the live menu still owns its cursor.
                sim.host
                    .io
                    .send_control(ControlC2S::ContainerAction {
                        op: ContainerOp::Click(ContainerSlot::Chest(0)),
                    })
                    .expect("return coal");
                sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::ContainerUpdated {slots,..}) if matches!(slots.as_slice(), [(0,s)] if s.item == coal.id())));
                assert!(!sim.host.inbox.iter().any(|e| matches!(
                    e,
                    ClientEvent::Control(ControlS2C::ContainerClosed { .. })
                )));
            } else {
                folder.stage_player();
            }
            actor.to_array()
        };
        std::mem::drop(sim); // No AppExit or final save on this path.
        folder.verify(case, expected_spawn, coal.id(), open);
    }

    /// Leaves a fully written player snapshot behind without changing the published manifest.
    fn stage_player(&self) {
        use std::fs;
        // Emulate a synced newer player file before the manifest rename.
        let orphan = self.0.join("checkpoints/g2/players");
        fs::create_dir_all(&orphan).expect("stage");
        let mut record: serde_json::Value = serde_json::from_slice(
            &fs::read(self.0.join("checkpoints/g1/players/actor.json"))
                .expect("committed player"),
        )
        .expect("player");
        *record.get_mut("inventory").expect("inventory field") =
            serde_json::json!([{"slot":0,"item":"horizon:coal","count":1}]);
        fs::write(
            orphan.join("actor.json"),
            serde_json::to_vec(&record).expect("encode"),
        )
        .expect("stage player");
        fs::File::open(orphan.join("actor.json"))
            .expect("open staged record")
            .sync_all()
            .expect("sync staged record");
    }

    /// Checks the welcome, inventory and chest over a fresh connection after reopening.
    fn verify(
        &self,
        case: RecoveryBoundary,
        expected_spawn: [f32; 3],
        coal: u16,
        open: ControlC2S,
    ) {
        use voxel_world::{Level, WorldSave};
        let rules = fixture_rules();
        let fingerprint = digest(&rules);
        let save = WorldSave::open(
            self.0.clone(),
            std::sync::Arc::clone(&rules.blocks.0),
        )
        .expect("open committed generation");
        assert_eq!(save.level().day_time, 12345);
        assert_eq!(Level::read(&self.0).expect("listing").day_time, 12345);
        let mut settings = config();
        settings.save = Some(save);
        let (server, client) = local_pair(2048);
        let mut app = settings
            .into_app(
                rules,
                ServerTransport::Integrated(ServerMux::new(server)),
            )
            .expect("fresh app");
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        let mut client = Client::hello(client, "actor", fingerprint);
        client.take(|| app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::Welcome {spawn,day_time:12345,..}) if spawn.map(f32::to_bits) == expected_spawn.map(f32::to_bits)));
        let inventory = client.take(
            || app.update(),
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::InventorySync { .. })
                )
            },
        );
        let ClientEvent::Control(ControlS2C::InventorySync {
            hotbar,
            slots,
            carried,
        }) = inventory
        else {
            unreachable!()
        };
        assert_eq!(
            hotbar,
            if case == RecoveryBoundary::BeforePublication {
                0
            } else {
                3
            }
        );
        assert_eq!(carried, None);
        let bag: u8 = slots
            .iter()
            .filter(|(_, s)| s.item == coal)
            .map(|(_, s)| s.count)
            .sum();
        assert_eq!(bag, u8::from(case != RecoveryBoundary::BeforePublication));
        assert_eq!(slots.len(), usize::from(bag));
        let chunk = ChunkPos::from_world(Simulation::CELL).0;
        client.take(|| app.update(), |e| baseline_at(e, chunk).is_some());
        client.io.send_control(open).expect("open restored block");
        let contents = client.take(
            || app.update(),
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::ContainerOpened { .. })
                )
            },
        );
        let ClientEvent::Control(ControlS2C::ContainerOpened { slots, .. }) =
            contents
        else {
            unreachable!()
        };
        let stored: u8 = slots
            .iter()
            .filter(|(_, s)| s.item == coal)
            .map(|(_, s)| s.count)
            .sum();
        assert_eq!(stored + bag, 1);
        if case == RecoveryBoundary::Disconnect {
            assert!(
                matches!(slots.as_slice(), [(_,s)] if s.count==2 && s.item!=coal)
            );
        }
    }
}

/// An unpublished player snapshot cannot duplicate the chest's unique item.
#[test]
fn crash_before_checkpoint_publication() {
    RecoveryFolder::exercise(RecoveryBoundary::BeforePublication);
}

/// Publishing the manifest moves ownership to the player exactly once.
#[test]
fn crash_after_checkpoint_publication() {
    RecoveryFolder::exercise(RecoveryBoundary::AfterPublication);
}

/// Disconnect persists motion, selection, inventory, chest contents, terrain and clock.
#[test]
fn disconnect_checkpoint_survives_restart() {
    RecoveryFolder::exercise(RecoveryBoundary::Disconnect);
}

/// A checkpoint preserves a tool in each hand and recovers private crafting items exactly once.
#[test]
fn live_crafting_and_equipped_tools_survive_checkpoint() {
    use voxel_inventory::{ItemStack, OFFHAND};
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("voxel-live-items-{}", std::process::id())),
    );
    let mut sim = Simulation::with_save(Some(&folder.0));
    let world = sim.app.world_mut();
    let items = &world.resource::<voxel_assets::Items>().0;
    let [pickaxe, coal, stone] =
        ["stone_pickaxe", "coal", "stone"].map(|name| {
            items
                .by_name(&format!("horizon:{name}").parse().expect("name"))
                .expect("item")
        });
    let tool = ItemStack::new(pickaxe, 1);
    for mut player in world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
    {
        if player.id.as_str() == "actor" {
            player.inventory =
                [(0, tool), (OFFHAND, tool)].into_iter().collect();
        } else {
            player.inventory = (0..OFFHAND)
                .map(|slot| {
                    (
                        slot,
                        if slot == 0 {
                            ItemStack::new(coal, 4)
                        } else {
                            ItemStack::new(stone, stone.max_stack_size())
                        },
                    )
                })
                .collect();
        }
    }
    sim.guest
        .io
        .send_control(ControlC2S::OpenInventory)
        .expect("open");
    for op in [
        ContainerOp::Click(ContainerSlot::Player(0)),
        ContainerOp::Half(ContainerSlot::CraftingGrid(0)),
    ] {
        sim.guest
            .io
            .send_control(ControlC2S::ContainerAction { op })
            .expect("move coal");
    }
    sim.guest.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::InventorySync {carried:Some(s),..}) if s.count == 3));
    // Leave just enough space for the cursor. The grid item must spill on restart.
    let world = sim.app.world_mut();
    world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
        .find(|p| p.id.as_str() == "observer")
        .expect("observer")
        .inventory = (0..OFFHAND)
        .map(|slot| {
            (
                slot,
                if slot == 0 {
                    ItemStack::new(coal, coal.max_stack_size() - 3)
                } else {
                    ItemStack::new(stone, stone.max_stack_size())
                },
            )
        })
        .collect();
    world.trigger(voxel_world::SaveWorld { wait: true });
    world.flush();
    drop(sim);
    let mut restarted = Simulation::with_save(Some(&folder.0));
    let world = restarted.app.world_mut();
    let mut players = world.query::<&voxel_server::ServerPlayer>();
    for player in players.iter(world) {
        assert_eq!(player.carried, None);
        if player.id.as_str() == "actor" {
            let occupied: Vec<_> = player
                .inventory
                .as_ref()
                .iter()
                .flatten()
                .copied()
                .collect();
            assert_eq!(occupied, [tool, tool]);
            assert_eq!(player.inventory.stack(OFFHAND), Some(tool));
        } else {
            assert_eq!(
                player.inventory.stack(0),
                Some(ItemStack::new(coal, coal.max_stack_size()))
            );
        }
    }
    let spills: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .map(DroppedItem::stack)
        .collect();
    assert_eq!(spills, [ItemStack::new(coal, 1)]);
}

/// Catalog validation, ordered broadcast and checkpoint replay survive a fresh server.
#[test]
fn restores_only_catalog_appearances() {
    let fixture = super::models::ModelDirectory::create();
    let save = fixture.0.join("save");
    let models = save.join("models");
    std::fs::create_dir_all(&models).expect("model directory");
    let zip = models.join("visitor.zip");
    std::fs::copy(fixture.0.join("visitor.zip"), &zip).expect("install model");
    std::fs::write(models.join("broken.zip"), b"invalid")
        .expect("corrupt fixture");
    let mut sim = Simulation::with_save(Some(&save));
    sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::YsmCatalog {packs})
        if matches!(packs.as_slice(), [entry] if entry.model_id == "visitor.zip" && entry.textures.iter().any(|t| t == "blue")
            && entry.pack_hash.0 == *blake3::hash(&std::fs::read(&zip).expect("zip bytes")).as_bytes())));
    let allowed = PlayerAppearanceWire::builder()
        .model("visitor.zip".into())
        .texture("blue".into())
        .build();
    let invalid = [
        PlayerAppearanceWire {
            model: "outsider".into(),
            ..allowed.clone()
        },
        PlayerAppearanceWire {
            texture: "unknown".into(),
            ..allowed.clone()
        },
        PlayerAppearanceWire {
            config_values: vec![("x".into(), ConfigValueWire::Int(1)); 65],
            ..allowed.clone()
        },
    ];
    for appearance in invalid.iter().chain([&allowed]) {
        sim.host
            .io
            .send_control(ControlC2S::SetAppearance(appearance.clone()))
            .expect("request");
    }
    let updated = |e: &ClientEvent| matches!(e, ClientEvent::Control(ControlS2C::PlayerAppearanceUpdated { player_id, appearance }) if player_id.as_str() == "actor" && appearance == &allowed);
    sim.host.take(|| sim.app.update(), updated);
    sim.guest.take(|| sim.app.update(), updated);
    assert!(!sim.guest.inbox.iter().any(|e| matches!(e, ClientEvent::Control(ControlS2C::PlayerAppearanceUpdated {appearance, ..}) if invalid.contains(appearance))));
    sim.app
        .world_mut()
        .trigger(voxel_world::SaveWorld { wait: true });
    sim.app.update();
    assert!(save.join("checkpoint.json").is_file());
    drop(sim);
    let mut restarted = Simulation::with_save(Some(&save));
    restarted.host.take(|| restarted.app.update(), updated);
    restarted.guest.take(|| restarted.app.update(), updated);
}

/// The observer receives changed public frames once and a later peer gets the same baseline.
#[test]
fn public_actions_reach_observers_and_late_joiners() {
    let mut sim = Simulation::new();
    sim.equip(sim.state("stone"), 3);
    let world = sim.app.world_mut();
    let mut actor = world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
        .find(|p| p.id.as_str() == "actor")
        .expect("actor");
    let stack = actor.inventory.stack(0).expect("stone");
    let main = voxel_inventory::ItemStack::new(
        stack.item,
        stack.item.max_stack_size(),
    );
    actor.inventory = [(1, main)].into_iter().collect();
    let drop =
        DroppedItem::new(stack, actor.motion.position + Vec3::Y, Vec3::ZERO)
            .expect("ground stack");
    world.spawn(drop);
    sim.guest.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::PlayerActionUpdated { player_id, action }) if player_id.as_str()=="actor" && action.main_hand == Some(stack.into()) && action.off_hand.is_none()));
    for request in [
        ControlC2S::OpenInventory,
        ControlC2S::ContainerAction {
            op: ContainerOp::Click(ContainerSlot::Player(0)),
        },
        ControlC2S::ContainerAction {
            op: ContainerOp::Click(ContainerSlot::Player(
                voxel_inventory::OFFHAND as u8,
            )),
        },
        ControlC2S::CloseContainer,
    ] {
        sim.host.io.send_control(request).expect("equip offhand");
    }
    sim.guest.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::PlayerActionUpdated { player_id, action }) if player_id.as_str()=="actor" && action.main_hand.is_none() && action.off_hand == Some(stack.into())));

    let appearance = PlayerAppearanceWire {
        config_values: vec![("v.hat".into(), ConfigValueWire::Int(2))],
        ..Default::default()
    };
    for control in [
        ControlC2S::SelectHotbar { slot: 1 },
        ControlC2S::TriggerSwing,
        ControlC2S::SetAppearance(appearance.clone()),
        ControlC2S::TriggerExtraAnim {
            name: Some("dance".into()),
            locked: true,
        },
    ] {
        sim.host.io.send_control(control).expect("send");
    }
    let changed = |e: &ClientEvent| {
        matches!(e, ClientEvent::Control(ControlS2C::PlayerActionUpdated {player_id, action})
        if player_id.as_str()=="actor" && action.main_hand == Some(main.into()) && action.off_hand == Some(stack.into()) && action.swing_tick.is_some() && matches!(&action.extra_anim, Some((n, t, true)) if n=="dance" && Some(*t)==action.swing_tick))
    };
    let frame = sim.guest.take(|| sim.app.update(), changed);
    let visible = |e: &ClientEvent| matches!(e, ClientEvent::Control(ControlS2C::PlayerAppearanceUpdated {player_id, appearance: a}) if player_id.as_str()=="actor" && *a == appearance);
    sim.guest.take(|| sim.app.update(), visible);
    let ServerTransport::Integrated(mux) =
        sim.app.world().resource::<ServerTransport>()
    else {
        unreachable!()
    };
    let mut later = Client::hello(
        QuicClient::connect(mux.local_addr().expect("listener"))
            .expect("connect"),
        "later",
        digest(&fixture_rules()),
    );
    later.take(|| sim.app.update(), visible);
    let replay = later.take(|| sim.app.update(), changed);
    assert!(
        matches!((frame,replay),(ClientEvent::Control(a),ClientEvent::Control(b)) if a == b)
    );
    sim.host
        .io
        .send_control(ControlC2S::TriggerExtraAnim {
            name: Some("x".repeat(129)),
            locked: false,
        })
        .expect("invalid clip");
    sim.advance(10);
    sim.guest.io.poll_events(&mut sim.guest.inbox);
    // A subsequent ordered appearance update acts as a delivery barrier for the invalid request.
    sim.host
        .io
        .send_control(ControlC2S::SetAppearance(Default::default()))
        .expect("reset form");
    sim.guest.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::PlayerAppearanceUpdated {player_id, appearance}) if player_id.as_str()=="actor" && appearance.config_values.is_empty()));
    assert!(!sim.guest.inbox.iter().any(|event| matches!(event, ClientEvent::Control(ControlS2C::PlayerActionUpdated {player_id, action}) if player_id.as_str() == "actor" && action.swing_tick.is_some())));
    sim.host
        .io
        .send_control(ControlC2S::TriggerExtraAnim {
            name: None,
            locked: false,
        })
        .expect("stop");
    sim.guest.take(|| sim.app.update(), |event| matches!(event, ClientEvent::Control(ControlS2C::PlayerActionUpdated {player_id, action}) if player_id.as_str()=="actor" && action.swing_tick.is_some() && action.extra_anim.is_none()));
}

/// A visible sunflower tip can be within client reach while its root
/// center is outside the server's ordinary center-distance tolerance.
#[test]
fn sunflower_tip_is_reachable_from_above() {
    let mut sim = Simulation::new();
    let grass = sim.state("veloren_flora");
    let floor = sim.state("veloren_grass");
    let world = sim.app.world_mut();
    let flower = world
        .resource::<voxel_assets::Blocks>()
        .0
        .with_property(grass, "source_sprite", "Sunflower")
        .unwrap();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain
                .set_block(Simulation::CELL - IVec3::Y, floor)
                .unwrap();
            terrain.set_block(Simulation::CELL, flower).unwrap();
        })
        .unwrap();
    sim.delta(Simulation::CELL, flower);
    let cell = Simulation::CELL.to_array();
    let start = || ControlC2S::StartMining {
        cell,
        expected_state: flower.0,
        tool_slot: 0,
    };
    sim.locate("actor", [13.5, 240., 4.5]);
    sim.action(start(), false);
    // Eye to root center is 5.57 blocks. The tip is less than five away.
    sim.locate("actor", [7.7, 244., 4.5]);
    // Replacing the same flower must follow the visible cap, including its
    // face. A ray passing through the empty space above cannot replace it.
    let stone = sim.state("stone");
    sim.equip(stone, 1);
    let tip = Simulation::CELL.as_vec3()
        + Vec3::new(0.5, voxel_block::plant::OVERHANG.y + 1., 0.5);
    let aim = tip - Vec3::new(7.7, 245.62, 4.5);
    let place = |look: Vec3| ControlC2S::PlaceBlock {
        target_cell: cell,
        face: Face::Up.index() as u8,
        hit_point: tip.to_array(),
        look_dir: look.to_array(),
        block_state: stone.0,
        sneaking: false,
    };
    sim.action(place(Vec3::NEG_X), false);
    sim.action(place(aim), true);
    sim.delta(Simulation::CELL, stone);
    sim.app
        .world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(Simulation::CELL, flower).unwrap();
        })
        .unwrap();
    sim.delta(Simulation::CELL, flower);
    sim.action(start(), true);
    sim.action(
        ControlC2S::FinishMining {
            cell,
            expected_state: flower.0,
        },
        true,
    );
    sim.delta(Simulation::CELL, BlockId::AIR);
}

/// A harvested plant retains its identity on both transports and cannot place a sibling sprite.
#[test]
fn harvested_flower_round_trips_with_authoritative_species() {
    let mut sim = Simulation::new();
    let grass = sim.state("veloren_flora");
    // A real flower now needs a holder for both the initial planting and replant.
    let floor = sim.state("veloren_grass");
    let world = sim.app.world_mut();
    let flower = world
        .resource::<voxel_assets::Blocks>()
        .0
        .with_property(grass, "source_sprite", "RedFlower")
        .expect("red flower");
    let item = world
        .resource::<voxel_assets::Items>()
        .0
        .block_drop(flower)
        .expect("flower item");
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain
                .set_block(Simulation::CELL - IVec3::Y, floor)
                .expect("soil");
            terrain.set_block(Simulation::CELL, flower).expect("plant");
        })
        .expect("seed test cell");
    sim.delta(Simulation::CELL, flower);
    let cell = Simulation::CELL.to_array();
    sim.action(
        ControlC2S::StartMining {
            cell,
            expected_state: flower.0,
            tool_slot: 0,
        },
        true,
    );
    sim.action(
        ControlC2S::FinishMining {
            cell,
            expected_state: flower.0,
        },
        true,
    );
    sim.delta(Simulation::CELL, BlockId::AIR);
    let visible = |event: &ClientEvent| matches!(event, ClientEvent::Control(ControlS2C::DropSpawned { stack, .. }) if stack.item == item.id() && stack.count == 1);
    sim.host.take(|| sim.app.update(), visible);
    sim.guest.take(|| sim.app.update(), visible);
    sim.locate("actor", [5.5, 240., 4.5]);
    sim.host.take(
        || sim.app.update(),
        |event| {
            matches!(
                event,
                ClientEvent::Control(ControlS2C::DropDespawned { .. })
            )
        },
    );
    sim.locate("actor", [3.5, 240., 4.5]);
    sim.place(grass, false);
    // A planted summer form keeps its season but chooses a pose at its new root.
    let planted = sim
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .with_property(flower, "season", "normal")
        .expect("summer plant");
    sim.place(planted, true);
    sim.delta(Simulation::CELL, planted);
}

/// Mining natural snow by hand, picking it up and placing it must not turn
/// the next bare-handed break into a no-drop action.
#[test]
fn snow_survives_repeated_bare_handed_harvests() {
    let mut sim = Simulation::new();
    let natural = sim.state("veloren_snow");
    let placed = sim.state("snow");
    let floor = sim.state("stone");
    let world = sim.app.world_mut();
    let snow = world
        .resource::<voxel_assets::Items>()
        .0
        .block_drop(natural)
        .unwrap();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain
                .set_block(Simulation::CELL - IVec3::Y, floor)
                .expect("floor");
            terrain.set_block(Simulation::CELL, natural).expect("snow");
        })
        .unwrap();
    let cell = Simulation::CELL.to_array();
    for state in [natural, placed] {
        sim.delta(Simulation::CELL, state);
        sim.action(
            ControlC2S::StartMining {
                cell,
                expected_state: state.0,
                tool_slot: 0,
            },
            true,
        );
        sim.advance(72);
        sim.action(
            ControlC2S::FinishMining {
                cell,
                expected_state: state.0,
            },
            true,
        );
        sim.delta(Simulation::CELL, BlockId::AIR);
        let world = sim.app.world_mut();
        let drop =
            world
                .query::<&DroppedItem>()
                .single(world)
                .unwrap_or_else(|err| {
                    panic!("expected one snow drop from {state:?}: {err}")
                });
        assert_eq!(drop.stack(), voxel_inventory::ItemStack::new(snow, 1));
        if state == natural {
            // Transfer the actual drop to the actor and consume that same stack.
            sim.locate("actor", [5.5, 240., 4.5]);
            sim.advance(48);
            sim.locate("actor", [3.5, 240., 4.5]);
            sim.place(placed, true);
        }
    }
}

/// A nearby local and QUIC peer see the same storm. Moving only one peer across
/// the negative cell boundary changes its interest, even with solar time paused.
#[test]
fn forecasts_are_authoritative_shared_and_follow_the_player() {
    use voxel_core::{WeatherGrid, WeatherKey};
    let mut sim = Simulation::new();
    let start = 123_450;
    sim.app.insert_resource(DayTime {
        ticks: start,
        advance: false,
    });
    let take = |event| match event {
        ClientEvent::Control(ControlS2C::WeatherSync { grid, .. }) => grid,
        _ => unreachable!("filtered forecast"),
    };
    let initial = |e: &ClientEvent| {
        matches!(e, ClientEvent::Control(
        ControlS2C::WeatherSync {grid, ..}
    ) if grid.key.start == start && grid.key.center == [0, 0])
    };
    let host = take(sim.host.take(|| sim.app.update(), initial));
    let guest = take(sim.guest.take(|| sim.app.update(), initial));
    assert_eq!(host, guest);
    let generator = sim.app.world().resource::<voxel_world::Generator>();
    assert_eq!(
        *host,
        WeatherGrid::gather(host.key, |cell| generator
            .config()
            .forecast(cell, start))
    );
    sim.locate("actor", [-1.5, 240., 4.5]);
    let shifted = take(sim.host.take(|| sim.app.update(), |e| {
        matches!(e, ClientEvent::Control(ControlS2C::WeatherSync { grid, .. })
            if grid.key.start == start && grid.key.center == [-1, 0])
    }));
    let boundary = bevy::math::DVec2::new(-0.01, 4.5);
    assert_eq!(
        host.sample(boundary, start as f64),
        shifted.sample(boundary, start as f64)
    );
    sim.app.world_mut().resource_mut::<DayTime>().ticks += WeatherKey::INTERVAL;
    let next = take(sim.guest.take(|| sim.app.update(), |e| {
        matches!(e, ClientEvent::Control(ControlS2C::WeatherSync {grid, ..}) if grid.key.start == start + WeatherKey::INTERVAL)
    }));
    assert_eq!(next.key.center, [0, 0]);
    let time = next.key.start as f64;
    assert_eq!(host.sample(boundary, time), next.sample(boundary, time));
    assert!(
        !sim.guest.inbox.iter().any(initial),
        "paused sky repeatedly sent the same interval"
    );
}

/// Stationary local and QUIC clients receive a mid-interval change once, even on a
/// paused server. The grid eases into the previous zone and then into natural weather.
#[test]
fn temporary_weather_zones_refresh_stationary_clients_and_expire() {
    use bevy::math::DVec2;
    use voxel_core::{Weather, WeatherKey, WeatherKind};
    use voxel_world::{WeatherSimulation, WeatherZone};
    let mut sim = Simulation::new();
    let start = 123_450;
    let step = WeatherKey::INTERVAL;
    let day = DayTime {
        ticks: start + 15,
        advance: false,
    };
    sim.app.insert_resource(day);
    let read = |e| match e {
        ClientEvent::Control(ControlS2C::WeatherSync { grid, .. }) => grid,
        _ => unreachable!("filtered forecast"),
    };
    let at = |tick| {
        move |e: &ClientEvent| {
            matches!(
                e, ClientEvent::Control(ControlS2C::WeatherSync {grid, ..})
                    if grid.key.start == tick && grid.key.center == [0, 0]
            )
        }
    };
    let base = read(sim.host.take(|| sim.app.update(), at(start)));
    let guest = read(sim.guest.take(|| sim.app.update(), at(start)));
    assert_eq!(base, guest);
    let center = DVec2::splat(256.);
    let adjacent = center + DVec2::new(-512., 0.);
    let outside = center + DVec2::splat(-512.);
    let override_zone =
        |app: &mut App, kind: WeatherKind, radius_cells, ticks| {
            app.world_mut()
                .resource_mut::<WeatherSimulation>()
                .add_zone(
                    &day,
                    ticks,
                    WeatherZone {
                        center: IVec2::new(4, 4),
                        radius_cells,
                        conditions: Weather::from(kind),
                    },
                )
        };
    assert!(override_zone(&mut sim.app, WeatherKind::Storm, 1, 3 * step));
    let storm = read(sim.host.take(|| sim.app.update(), at(start)));
    assert_eq!(storm, read(sim.guest.take(|| sim.app.update(), at(start))));
    let t = day.ticks as f64;
    assert_eq!(storm.sample(center, t).kind(), WeatherKind::Storm);
    assert_eq!(storm.sample(adjacent, t), storm.sample(center, t));
    assert_eq!(storm.sample(outside, t), base.sample(outside, t));
    assert!(override_zone(&mut sim.app, WeatherKind::Clear, 0, step));
    let clear = read(sim.host.take(|| sim.app.update(), at(start)));
    assert_eq!(clear, read(sim.guest.take(|| sim.app.update(), at(start))));
    assert_eq!(clear.sample(center, t).kind(), WeatherKind::Clear);
    assert_eq!(clear.sample(adjacent, t), storm.sample(adjacent, t));
    sim.advance(5);
    sim.host.io.poll_events(&mut sim.host.inbox);
    assert!(!sim.host.inbox.iter().any(at(start)));

    let mut previous = clear;
    for index in 1..=4 {
        let now = start + step * index;
        sim.app.world_mut().resource_mut::<DayTime>().ticks = now;
        let next = read(sim.host.take(|| sim.app.update(), at(now)));
        assert_eq!(next, read(sim.guest.take(|| sim.app.update(), at(now))));
        assert_eq!(
            previous.sample(center, now as f64),
            next.sample(center, now as f64)
        );
        if index == 2 {
            assert_eq!(
                next.sample(center, now as f64).kind(),
                WeatherKind::Storm
            );
        }
        previous = next;
    }
    let generator = sim.app.world().resource::<voxel_world::Generator>();
    let natural = voxel_core::WeatherGrid::gather(previous.key, |cell| {
        generator.config().forecast(cell, previous.key.start)
    });
    assert_eq!(*previous, natural);
}

/// Preserve all five timber products through real crafting messages, the
/// checkpoint codec and fresh local and QUIC sessions with empty client caches.
#[test]
fn distinct_timber_survives_quic_crafting_and_a_server_restart() {
    use voxel_inventory::ItemStack;
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("voxel-timber-{}", std::process::id())),
    );
    let mut sim = Simulation::with_save(Some(&folder.0));
    let world = sim.app.world_mut();
    let items = &world.resource::<voxel_assets::Items>().0;
    let blocks = &world.resource::<voxel_assets::Blocks>().0;
    let timber = blocks
        .tag(&"horizon:logs".parse().unwrap())
        .expect("log tag");
    let mut logs = Vec::new();
    let mut leaves = Vec::new();
    let mut boards = Vec::new();
    let mut fences = Vec::new();
    let mut gates = Vec::new();
    // Exercise both timber identities; one inventory can hold only one form
    // per family beside the 17 other distinct products.
    let mut bark = Vec::new();
    for entry in items.iter().filter(|entry| {
        entry.block.is_some_and(|block| {
            blocks.has_tag(blocks.default_state(block.kind), timber)
        })
    }) {
        if entry.name.path().ends_with("_wood") {
            bark.push(ItemStack::new(entry.item, 1));
            continue;
        }
        let species = entry
            .name
            .path()
            .strip_suffix("_log")
            .expect("named timber");
        let [leaf, plank, fence, gate] =
            ["leaves", "planks", "fence", "fence_gate"].map(|product| {
                let key = format!("horizon:{species}_{product}")
                    .parse()
                    .expect("name");
                items
                    .by_name(&key)
                    .unwrap_or_else(|| panic!("missing {key}"))
            });
        logs.push(ItemStack::new(entry.item, 1));
        leaves.push(ItemStack::new(leaf, 1));
        boards.push(ItemStack::new(plank, 4));
        fences.push(ItemStack::new(fence, 3));
        let gate = items.get(gate).unwrap().block.unwrap().placement_state(
            blocks,
            Face::Up,
            Vec3::X,
        );
        let open = if gates.len() % 2 == 0 {
            "true"
        } else {
            "false"
        };
        gates.push(blocks.with_property(gate, "open", open).expect("toggle"));
    }
    assert_eq!(logs.len(), 17);
    assert_eq!(bark.len(), 17);
    // Each bag holds two different products. The last product lives in
    // authoritative terrain, with an orientation and alternating open state.
    let mut guest_stock = logs.clone();
    guest_stock.extend(leaves.iter().copied());
    let mut host_stock = bark;
    host_stock.extend(fences);
    for mut player in world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
    {
        let stock = if player.id.as_str() == "observer" {
            &guest_stock
        } else {
            &host_stock
        };
        player.inventory = stock.iter().copied().enumerate().collect();
    }
    let gate_cell =
        |index: usize| IVec3::new(3 + i32::try_from(index).unwrap(), 240, 12);
    for (index, &state) in gates.iter().enumerate() {
        let cell = gate_cell(index);
        sim.app
            .world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, state).expect("install gate");
            })
            .unwrap();
        sim.delta(cell, state);
    }
    sim.guest
        .io
        .send_control(ControlC2S::OpenInventory)
        .expect("open");
    for (slot, plank) in boards.iter().copied().enumerate() {
        let slot = u8::try_from(slot).expect("player slot");
        for op in [
            ContainerOp::Click(ContainerSlot::Player(slot)),
            ContainerOp::Click(ContainerSlot::CraftingGrid(0)),
            ContainerOp::Craft { all: false },
            ContainerOp::Click(ContainerSlot::Player(slot)),
        ] {
            sim.guest
                .io
                .send_control(ControlC2S::ContainerAction { op })
                .expect("craft");
        }
        sim.guest.take(
            || sim.app.update(),
            |event| {
                matches!(event, ClientEvent::Control(ControlS2C::InventorySync {
                slots, carried: None, ..
            }) if slots.contains(&(slot, plank.into())))
            },
        );
    }
    sim.app
        .world_mut()
        .trigger(voxel_world::SaveWorld { wait: true });
    sim.app.world_mut().flush();
    drop(sim);

    let mut restarted = Simulation::with_save(Some(&folder.0));
    let inventory = |event: &ClientEvent| {
        matches!(
            event,
            ClientEvent::Control(ControlS2C::InventorySync { .. })
        )
    };
    let local = restarted.host.take(|| restarted.app.update(), inventory);
    let remote = restarted.guest.take(|| restarted.app.update(), inventory);
    restarted
        .app
        .world_mut()
        .run_system_once(move |world: VoxelWorld<'_, '_>| {
            use voxel_world::ReadVoxels;
            for (index, &state) in gates.iter().enumerate() {
                assert_eq!(world.view().block(gate_cell(index)), Some(state));
            }
        })
        .expect("read restored gates");
    boards.extend(leaves);
    for (event, expected) in [(local, host_stock), (remote, boards)] {
        let ClientEvent::Control(ControlS2C::InventorySync {
            slots,
            carried,
            ..
        }) = event
        else {
            panic!("missing inventory baseline")
        };
        assert!(carried.is_none());
        assert_eq!(slots.len(), expected.len());
        for (index, stack) in expected.into_iter().enumerate() {
            assert!(
                slots.contains(&(u8::try_from(index).unwrap(), stack.into())),
                "lost or merged timber in slot {index}"
            );
        }
    }
}

/// Actual wire negotiation must reject either a recipe yield change or a
/// different far-field forest, and still accept presentation-only changes.
#[test]
fn timber_handshake_covers_recipes_and_terrain_but_not_presentation() {
    use std::fs;
    let original = ContentRules::load_dir(&content()).expect("shipping rules");
    let expected = digest(&original);
    let (local, _host) = local_pair(32);
    let server = QuicServer::bind(loopback()).expect("bind");
    let address = server.local_addr();
    let mut mux = ServerMux::new(local);
    mux.attach_quic(server).expect("QUIC");
    let mut app = config()
        .into_app(original, ServerTransport::Integrated(mux))
        .expect("server");

    // Copy regular files only. A failed assertion must not affect the installed pack.
    let copy = std::env::temp_dir()
        .join(format!("voxel-timber-pack-{}", std::process::id()));
    fs::create_dir(&copy).expect("private pack");
    let folder = RecoveryFolder(copy);
    let mut dirs = vec![PathBuf::new()];
    while let Some(relative) = dirs.pop() {
        for file in fs::read_dir(content().join(&relative)).expect("directory")
        {
            let file = file.expect("entry");
            let dest = relative.join(file.file_name());
            let kind = file.file_type().expect("file type");
            if kind.is_dir() {
                fs::create_dir(folder.0.join(&dest)).expect("subdirectory");
                dirs.push(dest);
            } else if kind.is_file() {
                fs::copy(file.path(), folder.0.join(dest)).expect("pack file");
            }
        }
    }
    let recipe = folder.0.join("data/horizon/recipe/cherry_planks.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&recipe).unwrap()).unwrap();
    value["result"]["count"] = serde_json::json!(3);
    fs::write(&recipe, value.to_string()).unwrap();
    let changed =
        digest(&ContentRules::load_dir(&folder.0).expect("alternative yield"));
    value["result"]["count"] = serde_json::json!(4);
    fs::write(&recipe, value.to_string()).unwrap();
    // Same names and recipes cannot hide altered natural-trunk harvest semantics.
    let trunk = folder.0.join("data/horizon/block/cherry_log.json");
    let original = fs::read(&trunk).unwrap();
    let mut rules: serde_json::Value =
        serde_json::from_slice(&original).unwrap();
    rules["state_drops"][0]["item"] = "horizon:oak_wood".into();
    fs::write(&trunk, rules.to_string()).unwrap();
    let changed_drop = digest(
        &ContentRules::load_dir(&folder.0).expect("alternative harvest"),
    );
    fs::write(&trunk, original).unwrap();
    fs::write(folder.0.join("assets/horizon/lang/en_us.json"), "{}").unwrap();
    let mut pack = ContentRules::load_dir(&folder.0).expect("cosmetic pack");
    let mut settings: serde_json::Value =
        serde_json::from_str(&pack.worldgen.0).unwrap();
    settings["seed"] = serde_json::json!(7);
    settings["biome_colors"]["plains"]["grass"] =
        serde_json::json!([20, 30, 40]);
    pack.worldgen.0 = settings.to_string().into();
    let cosmetic = digest(&pack);
    // Both registries still have exactly the same block and item names.
    let families = settings["blocks"]["woodland"].as_object_mut().unwrap();
    let oak = families.remove("oak").unwrap();
    let cherry = families.insert("cherry".into(), oak).unwrap();
    families.insert("oak".into(), cherry);
    pack.worldgen.0 = settings.to_string().into();
    let remapped = digest(&pack);
    assert_ne!(changed, expected);
    assert_ne!(changed_drop, expected);
    assert_ne!(remapped, expected);
    assert_eq!(cosmetic, expected);

    for (id, hash) in [
        ("yield", changed),
        ("harvest", changed_drop),
        ("forest", remapped),
        ("visual", cosmetic),
    ] {
        let mut peer = Client::hello(
            QuicClient::connect(address).expect("connect"),
            id,
            hash,
        );
        let answer = peer.take(
            || app.update(),
            |event| {
                matches!(
                    event,
                    ClientEvent::Control(
                        ControlS2C::Welcome { .. } | ControlS2C::Reject { .. }
                    )
                )
            },
        );
        match answer {
            ClientEvent::Control(ControlS2C::Welcome { .. }) => {
                assert_eq!(id, "visual")
            },
            ClientEvent::Control(ControlS2C::Reject {
                reason: RejectReason::ContentMismatch,
            }) => assert_ne!(id, "visual"),
            _ => panic!("unexpected handshake result for {id}"),
        }
    }
}

/// An out-of-column QUIC observer must see the same sparse revisions as the
/// integrated builder, lose them outside interest and regain them on return.
#[test]
fn distant_landmark_replaces_lamps_and_retracts_demolished_walls() {
    let mut sim = Simulation::new();
    let cell = IVec3::new(3, 321, 6);
    let (pos, local) = ChunkPos::from_world(cell);
    let (index, bit) = local.landmark_address();
    let stone = sim.state("stone");
    let lamp = sim.state("lamp");
    let move_guest = |sim: &mut Simulation, x: f32| {
        let world = sim.app.world_mut();
        let (mut player, mut transform) = world
            .query::<(&mut voxel_server::ServerPlayer, &mut Transform)>()
            .iter_mut(world)
            .find(|(p, _)| p.id.as_str() == "observer")
            .unwrap();
        player.motion.position.x = x;
        transform.translation = player.motion.position;
    };
    move_guest(&mut sim, 384.);
    sim.guest.take(||sim.app.update(),|event|matches!(event,ClientEvent::Control(ControlS2C::UnloadColumns{keys,..}) if keys.contains(&[0,0])));
    let edit = |sim: &mut Simulation, state| {
        sim.app
            .world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, state)
            })
            .unwrap()
            .unwrap();
    };
    let sees = |event: &ClientEvent, state: BlockId| {
        let ClientEvent::Control(ControlS2C::Landmark {
            pos: coord,
            cells,
            ..
        }) = event
        else {
            return false;
        };
        *coord == pos.0.to_array()
            && if state == BlockId::AIR {
                cells.is_empty()
            } else {
                matches!(cells.as_slice(),[c] if c.index==index && c.solids.state==state && c.solids.bits==bit
                && c.lights.bits==if state==lamp {bit} else {0})
            }
    };
    edit(&mut sim, lamp);
    sim.host
        .take(|| sim.app.update(), |event| sees(event, lamp));
    sim.guest
        .take(|| sim.app.update(), |event| sees(event, lamp));
    move_guest(&mut sim, 2496.);
    sim.guest
        .take(|| sim.app.update(), |event| sees(event, BlockId::AIR));
    move_guest(&mut sim, 384.);
    sim.guest
        .take(|| sim.app.update(), |event| sees(event, lamp));
    for state in [stone, BlockId::AIR] {
        edit(&mut sim, state);
        sim.host
            .take(|| sim.app.update(), |event| sees(event, state));
        sim.guest
            .take(|| sim.app.update(), |event| sees(event, state));
    }
    assert!(!sim.guest.inbox.iter().any(|event|matches!(event,ClientEvent::Stream(StreamS2C::ChunkDelta(delta)) if delta.pos==pos.0.to_array())));
}

/// One partially fitting stack belongs to the first eligible body, then to the next after cooldown.
#[test]
fn partial_pickup_is_private_and_conserves_the_remainder() {
    use voxel_inventory::{ItemStack, OFFHAND};
    let mut sim = Simulation::new();
    sim.locate("observer", [3.5, 240., 4.5]);
    let world = sim.app.world_mut();
    let item = world
        .resource::<voxel_assets::Items>()
        .0
        .by_name(&"horizon:oak_log".parse().unwrap())
        .unwrap();
    let full = item.max_stack_size();
    let mut actor = world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
        .find(|p| p.id.as_str() == "actor")
        .unwrap();
    actor.inventory = (0..OFFHAND)
        .map(|i| {
            (
                i,
                ItemStack::new(item, if i == 0 { full - 3 } else { full }),
            )
        })
        .collect();
    let entity = world
        .spawn(
            DroppedItem::new(
                ItemStack::new(item, 8),
                Vec3::new(3.5, 240.5, 4.5),
                Vec3::ZERO,
            )
            .unwrap(),
        )
        .id();
    let receipt = |event: &ClientEvent| {
        matches!(
            event,
            ClientEvent::Control(ControlS2C::PickupReceipt { .. })
        )
    };
    let host = sim.host.take(|| sim.app.update(), receipt);
    assert!(
        matches!(host, ClientEvent::Control(ControlS2C::PickupReceipt { entries, .. })
        if entries == [PickupLine { item: item.id(), count: 3, durability: None }])
    );
    assert_eq!(
        sim.app
            .world()
            .get::<DroppedItem>(entity)
            .unwrap()
            .stack()
            .count,
        5
    );
    // Holding the rest on the ground until the next retry prevents double winners in one tick.
    let guest = sim.guest.take(|| sim.app.update(), receipt);
    assert!(
        matches!(guest, ClientEvent::Control(ControlS2C::PickupReceipt { entries, .. })
        if entries == [PickupLine { item: item.id(), count: 5, durability: None }])
    );
    let world = sim.app.world_mut();
    assert!(world.get::<DroppedItem>(entity).is_none());
    for p in world.query::<&voxel_server::ServerPlayer>().iter(world) {
        let count: usize = p
            .inventory
            .as_ref()
            .iter()
            .flatten()
            .filter(|s| s.item == item)
            .map(|s| usize::from(s.count))
            .sum();
        assert_eq!(
            count,
            if p.id.as_str() == "actor" {
                OFFHAND * usize::from(full)
            } else {
                5
            }
        );
        assert!(p.inventory.stack(OFFHAND).is_none());
    }
    sim.host.io.poll_events(&mut sim.host.inbox);
    assert!(!sim.host.inbox.iter().chain(&sim.guest.inbox).any(receipt));
}

/// Multiple stacks span storage cells in a single private event, with wear kept as a key.
#[test]
fn same_tick_pickup_batches_per_recipient_after_inventory() {
    use voxel_inventory::ItemStack;
    let mut sim = Simulation::new();
    let world = sim.app.world_mut();
    let [log, pick, coal] = ["oak_log", "iron_pickaxe", "coal"].map(|name| {
        world
            .resource::<voxel_assets::Items>()
            .0
            .by_name(&format!("horizon:{name}").parse().unwrap())
            .unwrap()
    });
    for stack in std::iter::repeat_n(ItemStack::new(log, 64), 4).chain([
        ItemStack::new(pick, 1),
        ItemStack::new(pick, 1).worn(3).unwrap(),
    ]) {
        world.spawn(
            DroppedItem::new(stack, Vec3::new(3.5, 240.5, 4.5), Vec3::ZERO)
                .unwrap(),
        );
    }
    world.spawn(
        DroppedItem::new(
            ItemStack::new(coal, 2),
            Vec3::new(9.5, 240.5, 4.5),
            Vec3::ZERO,
        )
        .unwrap(),
    );
    let receipt = |e: &ClientEvent| {
        matches!(e, ClientEvent::Control(ControlS2C::PickupReceipt { .. }))
    };
    let host = sim.host.take(|| sim.app.update(), receipt);
    let guest = sim.guest.take(|| sim.app.update(), receipt);
    let ClientEvent::Control(ControlS2C::PickupReceipt {
        server_tick,
        entries,
    }) = host
    else {
        unreachable!()
    };
    assert_eq!(entries.len(), 3);
    for (item, count, durability) in
        [(log, 256, None), (pick, 1, Some(0)), (pick, 1, Some(3))]
    {
        assert!(entries.contains(&PickupLine {
            item: item.id(),
            count,
            durability
        }));
    }
    assert!(
        matches!(guest, ClientEvent::Control(ControlS2C::PickupReceipt { server_tick: tick, entries })
        if tick == server_tick && entries == [PickupLine { item: coal.id(), count: 2, durability: None }])
    );
    // The preceding full sync must have been delivered on both links before either receipt.
    for (events, expected) in [(&sim.host.inbox, 258), (&sim.guest.inbox, 2)] {
        assert_eq!(events.iter().filter(|e| matches!(e, ClientEvent::Control(
            ControlS2C::InventorySync { slots, .. }) if slots.iter().map(|(_, s)| usize::from(s.count)).sum::<usize>() == expected
        )).count(), 1);
        assert!(!events.iter().any(receipt));
    }
    assert_eq!(
        sim.app
            .world_mut()
            .query::<&DroppedItem>()
            .iter(sim.app.world())
            .count(),
        0
    );
}

impl Simulation {
    /// Open one saved life on the test platform so both real transports see the same identity.
    fn wildlife(
        folder: &RecoveryFolder,
        kind: voxel_core::AnimalKind,
    ) -> (Self, NetEntityId, u16) {
        Self::wildlife_at(folder, kind, [5.5, 240., 4.5], [5.5, 240., 7.])
    }

    /// Position a real saved body independently of the initial observers for grazing-ray tests.
    fn wildlife_at(
        folder: &RecoveryFolder,
        kind: voxel_core::AnimalKind,
        feet: [f32; 3],
        observer: [f32; 3],
    ) -> (Self, NetEntityId, u16) {
        use std::sync::Arc;
        let rules = fixture_rules();
        let level = voxel_world::Level::builder()
            .name("Wildlife".into())
            .seed(0)
            .build();
        let mut save = voxel_world::WorldSave::create(
            folder.0.clone(),
            &level,
            Arc::clone(&rules.blocks.0),
        )
        .expect("create wildlife world");
        let animal = serde_json::json!({
            "home":[-1,0],"slot":0,"kind":kind,"position":feet,"yaw":0.,
            "last_safe":feet,"roam_center":feet,"feed_cooldown":0,"retained":false
        });
        let file = serde_json::json!({"chests":[],"furnaces":[],"drops":[],"fluid_ticks":[],"animals":[animal]});
        save.commit_checkpoint(
            &level,
            &serde_json::to_vec(&file).expect("serialize animal"),
            &Default::default(),
        )
        .expect("seed animal checkpoint");
        drop(save);
        let mut sim = Self::with_save(Some(&folder.0));
        let stone = sim.state("stone");
        sim.app
            .world_mut()
            .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
                for x in 4..=6 {
                    for z in 3..=10 {
                        edit.set_block(IVec3::new(x, 239, z), stone)
                            .expect("build platform");
                    }
                }
            })
            .expect("install platform");
        sim.locate("actor", observer);
        sim.locate("observer", observer);
        let item = rules
            .items
            .0
            .by_id(
                *rules.animal_foods.diet(kind).first().expect("enabled diet"),
            )
            .expect("food item");
        let world = sim.app.world_mut();
        for mut player in world
            .query::<&mut voxel_server::ServerPlayer>()
            .iter_mut(world)
        {
            player.inventory = [(0, voxel_inventory::ItemStack::new(item, 1))]
                .into_iter()
                .collect();
        }
        let seen = |event: &ClientEvent| {
            matches!(
                event,
                ClientEvent::Control(ControlS2C::AnimalSpawned { kind: seen, .. }) if *seen == kind
            )
        };
        let ClientEvent::Control(ControlS2C::AnimalSpawned { pose, .. }) =
            sim.host.take(|| sim.app.update(), seen)
        else {
            unreachable!()
        };
        let ClientEvent::Control(ControlS2C::AnimalSpawned {
            pose: other, ..
        }) = sim.guest.take(|| sim.app.update(), seen)
        else {
            unreachable!()
        };
        assert_eq!(pose.id, other.id);
        let frame = PlayerInputFrame::builder()
            .seq(InputSeq(1))
            .wish([0, 0])
            .flags(0)
            .yaw(0.)
            .pitch(((kind.size().y * 0.55 - 1.62) / 2.5).atan())
            .build();
        sim.host
            .io
            .send_datagram(DatagramC2S::InputBatch {
                frames: vec![frame],
            })
            .expect("host aim");
        sim.guest
            .io
            .send_datagram(DatagramC2S::InputBatch {
                frames: vec![frame],
            })
            .expect("guest aim");
        let guest_acked = |e: &ClientEvent| {
            matches!(
                e,
                ClientEvent::Datagram(DatagramS2C::WorldSnapshot { players, .. })
                    if players.iter().any(|p| p.player_id.as_str() == "observer"
                        && p.last_acked_seq == InputSeq(1))
            )
        };
        sim.guest.take(|| sim.app.update(), guest_acked);
        (sim, pose.id, item.id())
    }
}

impl<C: NetClient> Client<C> {
    /// Wait for exactly this response and leave other controls available for order checks.
    fn feed_result(&mut self, app: &mut App, request: u64) -> FeedOutcome {
        let event = self.take(
            || app.update(),
            |e| matches!(
                e,
                ClientEvent::Control(ControlS2C::FeedResult { request_id, .. })
                    if *request_id == request
            ),
        );
        let ClientEvent::Control(ControlS2C::FeedResult { result, .. }) = event
        else {
            unreachable!()
        };
        result
    }
}

/// A real host and QUIC peer can compete, but only one last item and one cooldown are committed.
#[test]
fn wildlife_feeding_is_atomic_private_and_idempotent() {
    for kind in voxel_core::AnimalKind::ALL {
        let folder = RecoveryFolder(std::env::temp_dir().join(format!(
            "wildlife-feed-{}-{}",
            kind.name(),
            std::process::id()
        )));
        let (mut sim, id, item) = Simulation::wildlife(&folder, kind);
        let feed = ControlC2S::FeedAnimal {
            id,
            request_id: 1,
            slot: 0,
            item,
        };
        sim.host.io.send_control(feed.clone()).unwrap();
        sim.guest.io.send_control(feed.clone()).unwrap();
        let local = sim.host.feed_result(&mut sim.app, 1);
        let remote = sim.guest.feed_result(&mut sim.app, 1);
        assert!(
            matches!(
                (local, remote),
                (FeedOutcome::Fed, FeedOutcome::Full)
                    | (FeedOutcome::Full, FeedOutcome::Fed)
            ),
            "{kind:?} {local:?} {remote:?}"
        );
        sim.host.io.send_control(feed).unwrap();
        assert_eq!(sim.host.feed_result(&mut sim.app, 1), local);
        let ate = |event: &ClientEvent| {
            matches!(
                event,
                ClientEvent::Control(ControlS2C::AnimalAte { id: seen, .. }) if *seen == id
            )
        };
        sim.host.take(|| sim.app.update(), ate);
        sim.guest.take(|| sim.app.update(), ate);
        for inbox in [&sim.host.inbox, &sim.guest.inbox] {
            assert!(!inbox.iter().any(ate));
            assert!(!inbox.iter().any(|e| matches!(
                e,
                ClientEvent::Control(
                    ControlS2C::PickupReceipt { .. }
                        | ControlS2C::BlockActionAck { .. }
                )
            )));
        }
        let world = sim.app.world_mut();
        assert_eq!(
            world
                .query::<&voxel_server::ServerPlayer>()
                .iter(world)
                .filter_map(|p| p.inventory.stack(0))
                .map(|s| u32::from(s.count))
                .sum::<u32>(),
            1
        );
        assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 0);
        let animal = world
            .resource::<voxel_world::Animals>()
            .active()
            .values()
            .find(|a| a.replication_id == Some(id.0))
            .unwrap();
        assert!(animal.cooldown() > 0);
        world.trigger(voxel_world::SaveWorld { wait: true });
        // Commit the deferred CheckpointReady observer before disposing of the server.
        world.flush();
        drop(sim);
        let mut sim = Simulation::with_save(Some(&folder.0));
        let restored = sim.host.take(
            || sim.app.update(),
            |e| matches!(
                e,
                ClientEvent::Control(ControlS2C::AnimalSpawned { kind: seen, .. }) if *seen == kind
            ),
        );
        // Restoring a meal carries the remaining gate without replaying its animation.
        assert!(matches!(
            restored,
            ClientEvent::Control(ControlS2C::AnimalSpawned { pose, feed_cooldown: 1..=150, .. })
                if pose.action != voxel_core::AnimalAction::Eat
        ));
        let world = sim.app.world_mut();
        assert_eq!(
            world
                .query::<&voxel_server::ServerPlayer>()
                .iter(world)
                .filter_map(|p| p.inventory.stack(0))
                .map(|s| u32::from(s.count))
                .sum::<u32>(),
            1
        );
        assert!(
            world
                .resource::<voxel_world::Animals>()
                .active()
                .values()
                .any(|a| a.kind() == kind && a.cooldown() > 0)
        );
    }
}

/// A stale intention never falls through to placement or spends a matching offhand stack.
#[test]
fn wildlife_refusals_preserve_both_hands_and_do_not_replay_older_numbers() {
    use voxel_inventory::OFFHAND;
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("wildlife-reject-{}", std::process::id())),
    );
    let (mut sim, id, item) =
        Simulation::wildlife(&folder, voxel_core::AnimalKind::Sailbuck);
    let feed = |request_id| ControlC2S::FeedAnimal {
        id,
        request_id,
        slot: 0,
        item,
    };
    sim.host
        .io
        .send_control(ControlC2S::FeedAnimal {
            id: NetEntityId(u64::MAX),
            request_id: 1,
            slot: 0,
            item,
        })
        .unwrap();
    assert_eq!(sim.host.feed_result(&mut sim.app, 1), FeedOutcome::Gone);
    sim.host.io.send_control(ControlC2S::OpenInventory).unwrap();
    sim.host.io.send_control(feed(2)).unwrap();
    assert_eq!(sim.host.feed_result(&mut sim.app, 2), FeedOutcome::Busy);
    sim.host
        .io
        .send_control(ControlC2S::CloseContainer)
        .unwrap();
    sim.host
        .io
        .send_control(ControlC2S::SelectHotbar { slot: 1 })
        .unwrap();
    sim.host.io.send_control(feed(3)).unwrap();
    assert_eq!(
        sim.host.feed_result(&mut sim.app, 3),
        FeedOutcome::WrongFood
    );
    sim.host
        .io
        .send_control(ControlC2S::SelectHotbar { slot: 0 })
        .unwrap();
    let stone = sim.state("stone");
    sim.app
        .world_mut()
        .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
            edit.set_block(IVec3::new(5, 241, 6), stone).unwrap();
        })
        .unwrap();
    sim.host.io.send_control(feed(4)).unwrap();
    assert_eq!(
        sim.host.feed_result(&mut sim.app, 4),
        FeedOutcome::OutOfReach
    );
    sim.app
        .world_mut()
        .run_system_once(|mut edit: VoxelWorld<'_, '_>| {
            edit.set_block(IVec3::new(5, 241, 6), BlockId::AIR).unwrap();
        })
        .unwrap();
    sim.locate("actor", [5.5, 240., 10.]);
    sim.host.io.send_control(feed(5)).unwrap();
    assert_eq!(
        sim.host.feed_result(&mut sim.app, 5),
        FeedOutcome::OutOfReach
    );
    sim.locate("actor", [5.5, 240., 7.]);
    let world = sim.app.world_mut();
    let foods = world.resource::<voxel_assets::AnimalFoods>();
    let wrong = foods.diet(voxel_core::AnimalKind::Reedheron)[0];
    let reed = world
        .resource::<voxel_assets::Items>()
        .0
        .by_id(wrong)
        .unwrap();
    let mut actor = world
        .query::<&mut voxel_server::ServerPlayer>()
        .iter_mut(world)
        .find(|p| p.id.as_str() == "actor")
        .unwrap();
    let original = actor.inventory.stack(0).unwrap();
    actor.inventory = [
        (0, voxel_inventory::ItemStack::new(reed, 1)),
        (OFFHAND, original),
    ]
    .into_iter()
    .collect();
    sim.host
        .io
        .send_control(ControlC2S::FeedAnimal {
            id,
            request_id: 6,
            slot: 0,
            item: wrong,
        })
        .unwrap();
    assert_eq!(
        sim.host.feed_result(&mut sim.app, 6),
        FeedOutcome::WrongFood
    );
    sim.host.io.send_control(feed(7)).unwrap();
    assert_eq!(
        sim.host.feed_result(&mut sim.app, 7),
        FeedOutcome::WrongFood
    );
    sim.host.io.send_control(feed(2)).unwrap();
    sim.advance(3);
    sim.host.io.poll_events(&mut sim.host.inbox);
    assert!(!sim.host.inbox.iter().any(|e| matches!(
        e,
        ClientEvent::Control(
            ControlS2C::FeedResult { .. }
                | ControlS2C::AnimalAte { .. }
                | ControlS2C::BlockActionAck { .. }
                | ControlS2C::PickupReceipt { .. }
        )
    )));
    let world = sim.app.world_mut();
    let actor = world
        .query::<&voxel_server::ServerPlayer>()
        .iter(world)
        .find(|p| p.id.as_str() == "actor")
        .unwrap();
    assert_eq!(actor.inventory.stack(OFFHAND), Some(original));
    assert_eq!(actor.inventory.stack(0).unwrap().item, reed);
}

/// A blocked manifest swap cannot publish an inventory debit without its animal cooldown.
#[test]
fn wildlife_failed_background_checkpoint_retries_as_one_generation() {
    use std::fs;
    use voxel_world::SaveWorld;
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("wildlife-crash-{}", std::process::id())),
    );
    let (mut sim, id, item) =
        Simulation::wildlife(&folder, voxel_core::AnimalKind::Sailbuck);
    let publish = |sim: &mut Simulation, wait| {
        sim.app.world_mut().trigger(SaveWorld { wait });
        sim.app.world_mut().flush();
    };
    publish(&mut sim, true);
    let manifest = folder.0.join("checkpoint.json");
    let previous = fs::read(&manifest).unwrap();
    let snapshot = |bytes: &[u8]| {
        let entry: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let read = |path: &serde_json::Value| {
            fs::read(folder.0.join(path.as_str().unwrap())).unwrap()
        };
        (read(&entry["players"]["actor"]), read(&entry["entities"]))
    };
    let before = snapshot(&previous);
    sim.host
        .io
        .send_control(ControlC2S::FeedAnimal {
            id,
            request_id: 1,
            slot: 0,
            item,
        })
        .unwrap();
    assert_eq!(sim.host.feed_result(&mut sim.app, 1), FeedOutcome::Fed);
    let obstruction = folder.0.join("checkpoint.json.tmp");
    fs::create_dir(&obstruction).unwrap();
    publish(&mut sim, false);
    // Flush the asynchronous attempt and the blocking retry while publication is still blocked.
    publish(&mut sim, true);
    assert_eq!(fs::read(&manifest).unwrap(), previous);
    assert_eq!(snapshot(&previous), before);
    fs::remove_dir(&obstruction).unwrap();
    publish(&mut sim, true);
    let current = fs::read(&manifest).unwrap();
    assert_ne!(current, previous);
    let (bag, entities) = snapshot(&current);
    let bag: serde_json::Value = serde_json::from_slice(&bag).unwrap();
    let entities: serde_json::Value =
        serde_json::from_slice(&entities).unwrap();
    assert_eq!(bag["inventory"], serde_json::json!([]));
    let animal = entities["animals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["home"] == serde_json::json!([-1, 0]))
        .unwrap();
    assert_eq!(animal["retained"], true);
    assert!(animal["feed_cooldown"].as_u64().unwrap() > 0);
}

/// Air placement is rejected against active wildlife and a departing observer stops receiving poses.
#[test]
fn wildlife_occupancy_and_interest_hysteresis_are_authoritative() {
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("wildlife-interest-{}", std::process::id())),
    );
    let (mut sim, id, _) =
        Simulation::wildlife(&folder, voxel_core::AnimalKind::Sailbuck);
    let stone = sim.state("stone");
    sim.equip(stone, 2);
    let feet = sim
        .app
        .world()
        .resource::<voxel_world::Animals>()
        .active()
        .values()
        .find(|a| a.replication_id == Some(id.0))
        .unwrap()
        .position();
    let cell = feet.floor().as_ivec3();
    sim.host.expect_action(
        &mut sim.app,
        ControlC2S::PlaceBlock {
            target_cell: cell.to_array(),
            face: Face::Up.index() as u8,
            hit_point: [0.5; 3],
            look_dir: [0., 0., -1.],
            block_state: stone.0,
            sneaking: true,
        },
        cell,
        false,
    );
    let world = sim.app.world_mut();
    assert_eq!(
        world
            .query::<&voxel_server::ServerPlayer>()
            .iter(world)
            .find(|p| p.id.as_str() == "actor")
            .unwrap()
            .inventory
            .stack(0)
            .unwrap()
            .count,
        2
    );
    // Hold the actor's food again so the same animal stays close while the observer changes range.
    let grass = world
        .resource::<voxel_assets::Blocks>()
        .0
        .state_by_name("veloren_flora[source_sprite=ShortGrass]")
        .unwrap();
    sim.equip(grass, 2);
    let departed = |e: &ClientEvent| {
        matches!(
            e,
            ClientEvent::Control(ControlS2C::AnimalDespawned { id: gone }) if *gone == id
        )
    };
    sim.locate("observer", [57.5, 240., 4.5]);
    sim.advance(12);
    sim.guest.io.poll_events(&mut sim.guest.inbox);
    assert!(!sim.guest.inbox.iter().any(departed));
    sim.locate("observer", [63.5, 240., 4.5]);
    sim.guest.take(|| sim.app.update(), departed);
    sim.advance(12);
    sim.guest.io.poll_events(&mut sim.guest.inbox);
    sim.guest.inbox.clear();
    sim.advance(38);
    sim.guest.io.poll_events(&mut sim.guest.inbox);
    assert!(!sim.guest.inbox.iter().any(|e| matches!(
        e,
        ClientEvent::Datagram(DatagramS2C::AnimalsSnapshot { animals, .. })
            if animals.iter().any(|pose| pose.id == id)
    )));
    sim.locate("observer", [54.5, 240., 4.5]);
    sim.advance(6);
    sim.guest.io.poll_events(&mut sim.guest.inbox);
    let arrived = |e: &ClientEvent| {
        matches!(
            e,
            ClientEvent::Control(ControlS2C::AnimalSpawned { pose, .. }) if pose.id == id
        )
    };
    assert!(!sim.guest.inbox.iter().any(arrived));
    sim.locate("observer", [11.5, 240., 4.5]);
    sim.guest.take(|| sim.app.update(), arrived);
}

/// The expanded aim volume can peek around a wall even when every real corner is hidden.
#[test]
fn wildlife_near_miss_needs_a_visible_witness_before_debit() {
    use voxel_core::AnimalKind;
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("wildlife-witness-{}", std::process::id())),
    );
    let feet = [5.42, 240., 4.5];
    let (mut sim, id, item) = Simulation::wildlife_at(
        &folder,
        AnimalKind::Sailbuck,
        feet,
        [5.42, 240., 6.],
    );
    let direction = Vec3::new(-0.03, -0.25, -1.).normalize();
    let frame = PlayerInputFrame::builder()
        .seq(InputSeq(2))
        .wish([0, 0])
        .flags(0)
        .yaw((-direction.x).atan2(-direction.z))
        .pitch(direction.y.asin())
        .build();
    sim.host
        .io
        .send_datagram(DatagramC2S::InputBatch {
            frames: vec![frame],
        })
        .unwrap();
    sim.host.take(|| sim.app.update(), |event| matches!(
        event, ClientEvent::Datagram(DatagramS2C::WorldSnapshot { players, .. })
            if players.iter().any(|p| p.player_id.as_str() == "actor" && p.last_acked_seq == InputSeq(2))
    ));
    sim.app
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    sim.locate("actor", [5.02, 240., 7.]);
    let stone = sim.state("stone");
    for (request_id, block, expected) in [
        (1, stone, FeedOutcome::OutOfReach),
        (2, BlockId::AIR, FeedOutcome::Fed),
    ] {
        sim.app
            .world_mut()
            .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
                for y in 240..=241 {
                    edit.set_block(IVec3::new(5, y, 5), block).unwrap();
                }
            })
            .unwrap();
        sim.host
            .io
            .send_control(ControlC2S::FeedAnimal {
                id,
                request_id,
                slot: 0,
                item,
            })
            .unwrap();
        assert_eq!(sim.host.feed_result(&mut sim.app, request_id), expected);
        let world = sim.app.world_mut();
        let actor = world
            .query::<&voxel_server::ServerPlayer>()
            .iter(world)
            .find(|player| player.id.as_str() == "actor")
            .unwrap();
        assert_eq!(actor.inventory.stack(0).is_none(), request_id == 2);
        let animal = world
            .resource::<voxel_world::Animals>()
            .active()
            .values()
            .find(|a| a.replication_id == Some(id.0))
            .unwrap();
        assert_eq!(animal.cooldown(), if request_id == 1 { 0 } else { 150 });
    }
}

/// A fresh reliable drop after every flush must not starve a previously admitted follower.
#[test]
fn wildlife_movement_survives_continuous_reliable_drop_spawns() {
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("wildlife-drops-{}", std::process::id())),
    );
    let (mut sim, id, item) =
        Simulation::wildlife(&folder, voxel_core::AnimalKind::Sailbuck);
    sim.locate("actor", [5.5, 240., 10.]);
    sim.locate("observer", [5.5, 240., 10.]);
    let food = sim
        .app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .by_id(item)
        .unwrap();
    let stack = voxel_inventory::ItemStack::new(food, 1);
    let mut events = Vec::new();
    sim.host.io.poll_events(&mut events);
    events.clear();
    for i in 0..31 {
        let at = Vec3::new(
            10.5 + (i % 6) as f32 * 2.5,
            240.,
            4.5 + (i / 6) as f32 * 2.5,
        );
        sim.app
            .world_mut()
            .spawn(DroppedItem::new(stack, at, Vec3::ZERO).unwrap());
        sim.app.update();
        sim.host.io.poll_events(&mut events);
        if i == 0 {
            events.clear();
        }
    }
    let drops = events
        .iter()
        .filter(|e| {
            matches!(e, ClientEvent::Control(ControlS2C::DropSpawned { .. }))
        })
        .count();
    let positions: Vec<_> = events
        .iter()
        .filter_map(|event| {
            if let ClientEvent::Datagram(DatagramS2C::AnimalsSnapshot {
                animals,
                ..
            }) = event
            {
                animals.iter().find(|a| a.id == id).map(|a| a.position[2])
            } else {
                None
            }
        })
        .collect();
    assert_eq!(drops, 30);
    assert_eq!(positions.len(), 10, "{positions:?}");
    assert!(positions.last().unwrap() - positions.first().unwrap() > 2.);
}

/// Interest re-entry preserves the cooldown; retiring and waking the same life assigns a new ID.
#[test]
fn wildlife_reentry_restores_cooldown_and_wake_allocates_a_fresh_network_lifetime()
 {
    use voxel_core::{AnimalAction, AnimalKind};
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("wildlife-wake-{}", std::process::id())),
    );
    let (mut sim, id, item) =
        Simulation::wildlife(&folder, AnimalKind::Sailbuck);
    sim.guest
        .io
        .send_control(ControlC2S::FeedAnimal {
            id,
            request_id: 1,
            slot: 0,
            item,
        })
        .unwrap();
    assert_eq!(sim.guest.feed_result(&mut sim.app, 1), FeedOutcome::Fed);
    let ClientEvent::Control(ControlS2C::AnimalAte { started, .. }) = sim.host.take(
        || sim.app.update(),
        |e| matches!(e, ClientEvent::Control(ControlS2C::AnimalAte { id: seen, .. }) if *seen == id),
    ) else { unreachable!() };
    // Change only altitude so the horizontal column stays installed for both observers.
    let high = [5.5, 340., 7.];
    let near = [5.5, 240., 7.];
    sim.locate("actor", high);
    sim.host.take(|| sim.app.update(), |e| matches!(e, ClientEvent::Control(ControlS2C::AnimalDespawned { id: seen }) if *seen == id));
    sim.advance(35);
    sim.locate("actor", near);
    let spawn = |event: &ClientEvent| {
        matches!(
            event,
            ClientEvent::Control(ControlS2C::AnimalSpawned {
                kind: AnimalKind::Sailbuck,
                ..
            })
        )
    };
    let ClientEvent::Control(ControlS2C::AnimalSpawned {
        server_tick,
        pose,
        feed_cooldown,
        ..
    }) = sim.host.take(|| sim.app.update(), spawn)
    else {
        unreachable!()
    };
    assert_eq!(pose.id, id);
    assert_ne!(pose.action, AnimalAction::Eat);
    assert!(feed_cooldown > 0);
    assert_eq!(server_tick.0 + u64::from(feed_cooldown), started.0 + 150);

    sim.locate("actor", high);
    sim.locate("observer", high);
    sim.advance(149);
    let lives = sim.app.world().resource::<voxel_world::Animals>();
    assert!(
        lives
            .active()
            .values()
            .any(|a| a.replication_id == Some(id.0))
    );
    sim.advance(1);
    let lives = sim.app.world().resource::<voxel_world::Animals>();
    assert!(lives.active().is_empty());
    assert_eq!(lives.dormant_count(), 1);
    sim.locate("actor", near);
    let ClientEvent::Control(ControlS2C::AnimalSpawned {
        pose,
        feed_cooldown,
        ..
    }) = sim.host.take(|| sim.app.update(), spawn)
    else {
        unreachable!()
    };
    assert_ne!(pose.id, id);
    assert_eq!(feed_cooldown, 0);
    let lives = sim.app.world().resource::<voxel_world::Animals>();
    assert_eq!(lives.active().len(), 1);
    assert_eq!(lives.dormant_count(), 0);
    assert!(lives.active().contains_key(&voxel_world::AnimalKey {
        home: [-1, 0],
        slot: 0
    }));
}
