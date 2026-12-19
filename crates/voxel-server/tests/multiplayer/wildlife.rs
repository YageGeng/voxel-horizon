//! Release measurements with actual 30 Hz schedules, admitted peers and packet codecs.
//! Set VOXEL_WILDLIFE_SMOKE=1 for an unpaced fixture check or VOXEL_WILDLIFE_SHORT=1
//! for one paced pass with a ten-second warm-up and a one-minute sample per scene.

use super::{authority::RecoveryFolder, stress::MeteredServer, *};
use bevy::{app::FixedMain, time::TimeUpdateStrategy};
use std::{collections::BTreeMap, sync::Arc};
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile, Chunk};
use voxel_core::{AnimalKind, DayTime};
use voxel_server::{ServerPlayer, metrics::PhaseTiming};
use voxel_world::{
    Animals, ChunkCoord, ChunkData, ChunkEntity, ChunkMap, Level, SaveWorld,
    WorldSave,
};

/// Block y of the installed arena surface. Chunk layer 0 is stone and every layer above
/// it is air, so animals and observers stand one layer above the world floor.
const GROUND: i32 = Chunk::SIZE;

/// Retain each fixed step across reporting windows only for this pressure fixture.
#[derive(Resource, Default)]
struct FixedSamples {
    start: Option<Instant>,
    steps: Vec<Duration>,
}

impl FixedSamples {
    /// Keep the pressure timer on the fixed driver even when the outer update rate changes.
    fn install(app: &mut App) {
        app.init_resource::<Self>().add_systems(
            FixedMain,
            (
                Self::begin.before(FixedMain::run_fixed_main),
                Self::end.after(FixedMain::run_fixed_main),
            ),
        );
    }

    /// Begin before the fixed driver enters FixedFirst, independent of the outer update.
    fn begin(mut samples: ResMut<'_, Self>) {
        samples.start = Some(Instant::now());
    }

    /// Include FixedLast and capture each catch-up step exactly once.
    fn end(mut samples: ResMut<'_, Self>) {
        let elapsed =
            samples.start.take().expect("start of fixed step").elapsed();
        samples.steps.push(elapsed);
    }
}

/// Per-update sampling would repeat an idle step and lose two of the three catch-up steps.
#[test]
fn pressure_sampler_counts_steps_across_idle_and_catch_up_updates() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, FixedSamples::install));
    for (steps, count) in [(0, 0), (3, 3), (0, 3), (1, 4)] {
        app.insert_resource(TimeUpdateStrategy::FixedTimesteps(steps));
        app.update();
        assert_eq!(app.world().resource::<FixedSamples>().steps.len(), count);
    }
}

/// Track observer lifetimes independently of simulation counters and other clients.
struct MeasuredPeer {
    client: Client<LocalClient>,
    live: std::collections::HashSet<NetEntityId>,
    bytes: usize,
}

impl From<Client<LocalClient>> for MeasuredPeer {
    /// Start an empty interest set, retaining any baselines queued during admission.
    fn from(client: Client<LocalClient>) -> Self {
        Self {
            client,
            live: default(),
            bytes: 0,
        }
    }
}

impl MeasuredPeer {
    /// Charge only measured frames, but enforce membership and lifecycle limits during warm-up too.
    fn receive(&mut self, charge: bool) -> usize {
        self.client.io.poll_events(&mut self.client.inbox);
        let mut controls = 0;
        let mut seen = 0;
        for event in self.client.inbox.drain(..) {
            match &event {
                ClientEvent::Datagram(
                    packet @ DatagramS2C::AnimalsSnapshot { animals, .. },
                ) => {
                    assert!(
                        animals.iter().all(|pose| self.live.contains(&pose.id))
                    );
                    if charge {
                        self.bytes +=
                            encode_frame(packet).expect("valid pose").len();
                    }
                },
                ClientEvent::Control(
                    ctrl @ ControlS2C::AnimalSpawned { pose, .. },
                ) => {
                    assert!(self.live.insert(pose.id));
                    controls += encode_frame(ctrl).expect("baseline").len();
                    seen += 1;
                },
                ClientEvent::Control(ControlS2C::AnimalDespawned { id }) => {
                    assert!(self.live.remove(id))
                },
                ClientEvent::Disconnected(reason) => {
                    assert!(reason.is_empty(), "unexpected disconnect {reason}")
                },
                _ => {},
            }
        }
        assert!(
            seen <= AnimalPose::MAX_VISIBLE
                && self.live.len() <= AnimalPose::MAX_VISIBLE
        );
        controls
    }
}

/// Each dispersed player has independent admission and column interest.
#[derive(Clone, Copy, Debug)]
struct Scenario {
    players: usize,
    animals: usize,
    block: bool,
}

impl Scenario {
    /// The one-player arena spans nine habitat cells, the dispersed arenas meet at cell corners.
    fn center(self, player: usize) -> IVec3 {
        if self.players == 1 {
            IVec3::new(32, GROUND, 32)
        } else {
            IVec3::new(player as i32 * 256, GROUND, 0)
        }
    }

    /// Reserve exact quota-compliant positions for 24 nearby or eight per remote camp.
    fn position(self, i: usize) -> Vec3 {
        let player = i % self.players;
        let n = (i / self.players) as i32;
        let mut cell = self.center(player);
        if self.players > 1 {
            cell.x += if n % 2 == 0 { 5 } else { -5 };
            cell.z += (n / 2) * 4 - 6;
        } else {
            let along = 6 * (n % 4) - 9;
            let (x, z) = match n / 4 {
                0 => (along, 8),
                1 => (-34, along),
                2 => (33, along),
                3 => (along, -34),
                4 => (along, 33),
                _ => (
                    if n % 2 == 0 { -33 } else { 32 },
                    if n % 4 < 2 { -33 } else { 32 },
                ),
            };
            cell += IVec3::new(x, 0, z);
        }
        cell.as_vec3() + Vec3::new(0.5, 0., 0.5)
    }

    /// Include ten thousand distant retained lives without placing them on a per-tick work list.
    fn open(self, rules: &ContentRules, folder: &Path) -> WorldSave {
        let level = Level::builder()
            .name("Measured wildlife".into())
            .seed(20261128)
            .spawn(Some(self.center(0).to_array()))
            .build();
        let mut save = WorldSave::create(
            folder.into(),
            &level,
            Arc::clone(&rules.blocks.0),
        )
        .expect("isolated level");
        let records: Vec<_> = (0..(10000 + self.animals))
            .map(|i| {
                let home = [5000 + i as i32, 17];
                // An opt-in close visitor exercises the overlap of fear and attraction
                // in the same pressure fixture without changing the paced baseline.
                let p = if i < self.animals
                    && i < self.players
                    && std::env::var_os("VOXEL_WILDLIFE_CLOSE").is_some()
                {
                    self.center(i).as_vec3() + Vec3::new(1.5, 0., 0.5)
                } else if i < self.animals {
                    self.position(i)
                } else {
                    Vec3::new((64 * home[0]) as f32, GROUND as f32, 1088.)
                };
                let kind = AnimalKind::ALL.get(i % 3).expect("kind");
                serde_json::json!({
                    "home": home, "slot": 0, "kind": kind, "position": p,
                    "yaw": 0., "last_safe": p, "roam_center": p,
                    "retained": true, "feed_cooldown": 0
                })
            })
            .collect();
        let entities = serde_json::json!({
            "animals": records, "chests": [], "drops": [], "furnaces": [], "fluid_ticks": []
        });
        let json = serde_json::to_vec(&entities).expect("world records");
        // Admit each peer at its own site before the first streaming plan can retire a remote lane.
        let players: BTreeMap<_, _> = (0..self.players).map(|index| {
            let position = self.center(index).as_vec3() + Vec3::new(0.5, 0., 0.5);
            let player = serde_json::json!({
                "appearance": PlayerAppearanceWire::default(),
                "position": position, "velocity": [0., 0., 0.],
                "yaw": 0., "pitch": 0., "hotbar": 0, "inventory": [],
                "carried": null, "crafting": [], "on_ground": true, "in_water": false
            });
            (
                PlayerId::new(format!("player{index}")).expect("peer name"),
                serde_json::to_vec(&player).expect("saved player"),
            )
        }).collect();
        save.commit_checkpoint(&level, &json, &players)
            .expect("checkpoint");
        drop(save);
        WorldSave::open(folder.into(), Arc::clone(&rules.blocks.0))
            .expect("reopen")
    }

    /// Complete real chunks keep every run independent of asynchronous regional generation.
    fn install(self, world: &mut World) {
        let stone = world
            .resource::<voxel_assets::Blocks>()
            .0
            .state_by_name("stone")
            .expect("stone");
        let floor = Arc::new(Chunk::Uniform(stone));
        let air = Arc::new(Chunk::Uniform(BlockId::AIR));
        let plains = Arc::new(BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
        });
        let mut map = ChunkMap::default();
        for i in 0..self.players {
            let origin = ChunkPos::from_world(self.center(i)).0.0;
            for x in -3..=3 {
                for z in -3..=3 {
                    if x * x + z * z > 12 {
                        continue;
                    }
                    let key = origin.xz() + IVec2::new(x, z);
                    for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                        let pos = ChunkPos(IVec3::new(key.x, y, key.y));
                        let data = Arc::clone(if y * Chunk::SIZE < GROUND {
                            &floor
                        } else {
                            &air
                        });
                        let entity = world
                            .spawn((
                                ChunkCoord(pos),
                                ChunkData(data),
                                ChunkEntity,
                            ))
                            .id();
                        map.0.insert(pos, entity);
                    }
                    map.0.set_biomes(key, Arc::clone(&plains));
                }
            }
        }
        world.insert_resource(map);
    }

    /// Admit real peers, bind the installed columns and start a fixed-rate simulation clock.
    fn connect(
        self,
        rules: ContentRules,
        save: WorldSave,
    ) -> (App, Vec<MeasuredPeer>) {
        let fingerprint = digest(&rules);
        let (links, mut clients): (Vec<_>, Vec<_>) = (0..self.players)
            .map(|i| {
                let (link, io) = local_pair(2048);
                (link, Client::hello(io, &format!("player{i}"), fingerprint))
            })
            .unzip();
        let mut server = config();
        server.view_radius = 2;
        server.save = Some(save);
        let mut app = server
            .into_app(
                rules,
                ServerTransport::Custom(Box::new(MeteredServer::from(links))),
            )
            .expect("server");
        self.install(app.world_mut());
        // Bracket every fixed schedule, even if one update runs zero or several steps.
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO))
            .add_plugins(FixedSamples::install);
        app.update();
        app.update();
        let world = app.world_mut();
        let mut count = 0;
        for (mut player, mut anchor) in world
            .query::<(&mut ServerPlayer, &mut Transform)>()
            .iter_mut(world)
        {
            let i = player
                .id
                .as_str()
                .trim_start_matches("player")
                .parse()
                .expect("peer index");
            player.motion.position =
                self.center(i).as_vec3() + Vec3::new(0.5, 0., 0.5);
            anchor.translation = player.motion.position;
            count += 1;
        }
        assert_eq!(count, self.players);
        // The bootstrap circle omits one diagonal camp. Real clients also request that column.
        if self.players == 1 {
            let client = clients.first_mut().expect("one observer");
            client.io.poll_events(&mut client.inbox);
            let epoch = client
                .inbox
                .iter()
                .find_map(|event| match event {
                    ClientEvent::Control(ControlS2C::Welcome {
                        chunk_epoch,
                        ..
                    }) => Some(*chunk_epoch),
                    _ => None,
                })
                .expect("welcome before requests");
            client
                .io
                .send_control(ControlC2S::RequestColumns {
                    epoch,
                    keys: vec![[-1, -1]],
                })
                .expect("diagonal subscription");
        }
        app.insert_resource(TimeUpdateStrategy::ManualDuration(DayTime::TICK));
        (app, clients.into_iter().map(MeasuredPeer::from).collect())
    }

    /// Measure actual delivery bytes and the maxima of all deterministic search counters.
    fn run(self, round: usize, smoke: bool) {
        let folder = RecoveryFolder(
            std::env::temp_dir()
                .join(format!("vh-measure-{}-{round}", std::process::id())),
        );
        let rules = fixture_rules();
        let save = self.open(&rules, &folder.0);
        let gate = rules
            .blocks
            .0
            .state_by_name("oak_fence_gate[facing=east,open=false]")
            .expect("gate");
        let (mut app, mut clients) = self.connect(rules, save);
        // Keep the short paced run distinct from smoke tests and the full release sample.
        let (warm, samples) = if smoke {
            (100, 300)
        } else if std::env::var_os("VOXEL_WILDLIFE_SHORT").is_some() {
            (300, 1800)
        } else {
            (900, 5400)
        };
        let pace =
            !smoke && std::env::var_os("VOXEL_WILDLIFE_UNPACED").is_none();
        let mut peak_visible = 0;
        // Share production work-counter aggregation across this longer measurement.
        let mut peak = voxel_world::WildlifeStats::default();
        let mut burst = 0;
        // Use an external timer as well so overhead in Update and reporting remains visible.
        let mut updates = Vec::with_capacity(samples as usize);
        let mut last = Instant::now();
        let start = last;
        for step in 0..warm + samples {
            if step == warm {
                let mut fixed = app.world_mut().resource_mut::<FixedSamples>();
                fixed.steps.clear();
                fixed.steps.reserve(samples as usize);
                last = Instant::now();
            }
            if self.block && step % 12 == 0 {
                let state = if step % 24 == 0 { gate } else { BlockId::AIR };
                app.world_mut()
                    .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
                        for i in 0..self.players {
                            for z in -2..=2 {
                                edit.set_block(
                                    self.center(i) + IVec3::new(3, 0, z),
                                    state,
                                )
                                .expect("change gate");
                            }
                        }
                    })
                    .expect("barrier system");
            }
            let update_start = Instant::now();
            app.update();
            if step >= warm {
                updates.push(update_start.elapsed());
            }
            for client in &mut clients {
                let sent = client.receive(step >= warm);
                peak_visible = peak_visible.max(client.live.len());
                burst = burst.max(sent);
            }
            if step >= warm {
                let animals = app.world().resource::<Animals>();
                let stats = animals.stats;
                assert_eq!(
                    animals.active().len(),
                    self.animals,
                    "lost active animal at {step}: {:?}",
                    (0..self.animals)
                        .filter(|i| !animals.active().contains_key(
                            &voxel_world::AnimalKey {
                                home: [5000 + *i as i32, 17],
                                slot: 0
                            }
                        ))
                        .collect::<Vec<_>>()
                );
                assert_eq!(animals.dormant_count(), 10000);
                peak.observe(stats);
            }
            if pace {
                let next = start + DayTime::TICK * (step + 1);
                if let Some(left) = next.checked_duration_since(Instant::now())
                {
                    std::thread::sleep(left);
                }
            }
        }
        assert_eq!(peak_visible, self.animals / self.players);
        let elapsed = last.elapsed().as_secs_f64();
        // Report a single exact distribution across many normal reporting windows.
        let mut fixed = app.world_mut().resource_mut::<FixedSamples>();
        assert_eq!(fixed.steps.len(), samples as usize);
        let [times, full] = [&mut fixed.steps, &mut updates].map(|samples| {
            let t = PhaseTiming::from(samples.as_mut_slice());
            [t.p50, t.p95, t.p99].map(|v| v.as_secs_f64() * 1e6)
        });
        let maxima = [
            peak.expansions,
            peak.neighbors,
            peak.jumps,
            peak.waiting,
            peak.searches,
            peak.perceptions,
            peak.probe_reads,
        ];
        assert!(
            maxima
                .into_iter()
                .zip([256, 1024, 8, 128, 8, 24, 4096])
                .all(|(actual, bound)| actual <= bound)
        );
        let max_bytes =
            clients.iter().map(|peer| peer.bytes).max().unwrap_or(0);
        let bps = max_bytes * 30 / samples as usize;
        assert!(bps <= 12 * 1024);
        // Report complete updates separately from fixed schedules for like-for-like comparisons.
        println!(
            "C2 round={round} {self:?} warm={warm} n={samples} seconds={elapsed:.3} fixed_us={times:.3?} work={maxima:?} pose_Bps={bps} burst_B={burst} peak_visible={peak_visible} update_us={full:.3?}"
        );
    }
}

/// Five matched conditions; the additional empty 16-player round isolates roster costs.
#[test]
#[ignore = "release 30 Hz wildlife pressure, three rounds with 30 s warm-up and 180 s capture"]
fn measured_wildlife_pressure() {
    let smoke = std::env::var_os("VOXEL_WILDLIFE_SMOKE").is_some();
    // A long hardware run can repeat an individual condition without discarding other rounds.
    let only = std::env::var("VOXEL_WILDLIFE_EPOCH")
        .ok()
        .map(|v| v.parse::<usize>().expect("epoch number"));
    let mut epoch = 0;
    // Only the default release benchmark needs three full repetitions.
    let short = smoke || std::env::var_os("VOXEL_WILDLIFE_SHORT").is_some();
    for round in 1..=if short { 1 } else { 3 } {
        for (players, animals, block) in [
            (1, 0, false),
            (1, 24, false),
            (16, 0, false),
            (16, 128, false),
            (16, 128, true),
        ] {
            epoch += 1;
            if only.is_some_and(|index| index != epoch) {
                continue;
            }
            Scenario {
                players,
                animals,
                block,
            }
            .run(round, smoke);
        }
    }
}

/// Time complete synchronous publication and fresh manifest validation including sparse indexing.
#[test]
#[ignore = "release disk timings for ten thousand retained animals"]
fn measured_wildlife_checkpoint() {
    let rules = fixture_rules();
    let folder = RecoveryFolder(
        std::env::temp_dir().join(format!("vh-dormant-{}", std::process::id())),
    );
    let scenario = Scenario {
        players: 1,
        animals: 0,
        block: false,
    };
    let mut server = config();
    server.save = Some(scenario.open(&rules, &folder.0));
    let blocks = Arc::clone(&rules.blocks.0);
    let (host, _) = local_pair(128);
    let mut app = server
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(host)))
        .unwrap();
    app.update();
    assert_eq!(app.world().resource::<Animals>().dormant_count(), 10000);
    let mut write = Vec::new();
    for _ in 0..5 {
        let begin = Instant::now();
        app.world_mut().trigger(SaveWorld { wait: true });
        app.world_mut().flush();
        write.push(begin.elapsed().as_secs_f64() * 1000.);
    }
    drop(app);
    let bytes =
        std::fs::metadata(folder.0.join("checkpoints/g6/entities.json"))
            .unwrap()
            .len();
    let mut read = Vec::new();
    for _ in 0..5 {
        let begin = Instant::now();
        let reopened =
            WorldSave::open(folder.0.clone(), Arc::clone(&blocks)).unwrap();
        read.push(begin.elapsed().as_secs_f64() * 1000.);
        drop(reopened);
    }
    println!(
        "C2 dormant=10000 file_bytes={bytes} publication_ms={write:.3?} open_ms={read:.3?}"
    );
}

/// Reject a disabled species without taking the writer or recreating the working regions.
#[test]
fn incompatible_diet_leaves_existing_working_data_untouched() {
    let folder = RecoveryFolder(
        std::env::temp_dir().join(format!("vh-diet-{}", std::process::id())),
    );
    let mut rules = fixture_rules();
    let level = Level::builder().name("diet".into()).seed(7).build();
    let mut save = WorldSave::create(
        folder.0.clone(),
        &level,
        Arc::clone(&rules.blocks.0),
    )
    .unwrap();
    let mut file: serde_json::Value =
        save.read_json("entities.json").unwrap().unwrap();
    file["animals"] = serde_json::json!([{
        "home": [1, 0], "slot": 0, "kind": "hazelcurl", "position": [0.,0.,0.],
        "yaw": 0., "last_safe": [0.,0.,0.], "roam_center":[0.,0.,0.],
        "retained": true, "feed_cooldown": 0
    }]);
    save.commit_checkpoint(
        &level,
        &serde_json::to_vec(&file).unwrap(),
        &default(),
    )
    .unwrap();
    drop(save);
    let marker = folder.0.join("checkpoints/working/leave-me");
    std::fs::write(&marker, b"unpublished").unwrap();
    let mut server = config();
    server.save = Some(
        WorldSave::open(folder.0.clone(), Arc::clone(&rules.blocks.0)).unwrap(),
    );
    rules.animal_foods = default();
    let (host, _client) = local_pair(16);
    let error = server
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(host)))
        .expect_err("disabled species");
    assert!(error.to_string().contains("hazelcurl"));
    assert_eq!(std::fs::read(&marker).unwrap(), b"unpublished");
}

/// A full reliable transport must withhold that particular life until its baseline is accepted.
#[test]
fn wildlife_never_sends_poses_ahead_of_a_blocked_baseline() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("vh-full-spawn-{}", std::process::id())),
    );
    let rules = fixture_rules();
    let scenario = Scenario {
        players: 1,
        animals: 1,
        block: false,
    };
    let mut settings = config();
    settings.save = Some(scenario.open(&rules, &folder.0));
    let (link, io) = local_pair(2048);
    let mut client = Client::hello(io, "player0", digest(&rules));
    let held = Arc::new(AtomicUsize::new(1));
    let mut transport = MeteredServer::from(vec![link]);
    transport.held_spawns = Some(Arc::clone(&held));
    let mut app = settings
        .into_app(rules, ServerTransport::Custom(Box::new(transport)))
        .unwrap();
    scenario.install(app.world_mut());
    app.insert_resource(TimeUpdateStrategy::ManualDuration(DayTime::TICK));
    let mut events = Vec::new();
    // Column serialization may finish on a later worker frame under parallel test load.
    // Start counting the blocked window only after the transport has refused a baseline.
    let deadline = Instant::now() + Duration::from_secs(5);
    while held.load(Ordering::Relaxed) == 1 {
        assert!(Instant::now() < deadline, "no baseline attempted");
        app.update();
        client.io.poll_events(&mut events);
        std::thread::yield_now();
    }
    for _ in 0..75 {
        app.update();
        client.io.poll_events(&mut events);
    }
    assert!(held.load(Ordering::Relaxed) > 2);
    assert!(!events.iter().any(|e| matches!(
        e,
        ClientEvent::Control(ControlS2C::AnimalSpawned { .. })
            | ClientEvent::Datagram(DatagramS2C::AnimalsSnapshot { .. })
    )));
    // Let interest expire while the spawn is blocked. Releasing the transport must
    // not deliver a stale baseline or a departure for a life it never accepted.
    let move_observer = |app: &mut App, height: f32| {
        let world = app.world_mut();
        let (mut player, mut anchor) = world
            .query::<(&mut ServerPlayer, &mut Transform)>()
            .single_mut(world)
            .unwrap();
        player.motion.position.y = height;
        player.motion.velocity = Vec3::ZERO;
        anchor.translation = player.motion.position;
    };
    move_observer(&mut app, GROUND as f32 + 65.);
    app.update();
    held.store(0, Ordering::Relaxed);
    for _ in 0..3 {
        app.update();
        client.io.poll_events(&mut events);
    }
    assert!(!events.iter().any(|event| matches!(
        event,
        ClientEvent::Control(
            ControlS2C::AnimalSpawned { .. }
                | ControlS2C::AnimalDespawned { .. }
        ) | ClientEvent::Datagram(DatagramS2C::AnimalsSnapshot { .. })
    )));
    move_observer(&mut app, GROUND as f32);
    for _ in 0..65 {
        app.update();
        client.io.poll_events(&mut events);
    }
    let mut live = None;
    let mut poses = 0;
    for event in events {
        match event {
            ClientEvent::Control(ControlS2C::AnimalSpawned {
                pose, ..
            }) => {
                assert!(live.replace(pose.id).is_none());
            },
            ClientEvent::Datagram(DatagramS2C::AnimalsSnapshot {
                animals,
                ..
            }) => {
                assert!(animals.iter().all(|pose| Some(pose.id) == live));
                poses += 1;
            },
            _ => {},
        }
    }
    assert!(live.is_some() && poses > 0);
}
