//! Mine a seeded cottage over both transports and reopen the published checkpoint.
use super::{
    authority::{RecoveryFolder, Simulation},
    *,
};
use std::sync::Arc;
use voxel_block::{BlockId, Face};
use voxel_server::ServerPlayer;
use voxel_world::{
    ChunkData, ChunkMap, DroppedItem, Landmarks, Level, SaveWorld, WorldSave,
};

// This natural doorway crosses X=0, Z=0 and Y=192. Only the spawn is staged.
const FLOOR: IVec3 = IVec3::new(-2, 192, -1);
const POSTS: [IVec3; 2] = [IVec3::new(-5, 193, 0), IVec3::new(1, 193, 1)];

impl Simulation {
    /// Load the normal pack and connect to a real generated or previously dismantled site.
    fn cottage(folder: &RecoveryFolder) -> Self {
        let rules =
            ContentRules::load_dir(&content()).expect("shipped content");
        let blocks = Arc::clone(&rules.blocks.0);
        let save = if folder.0.join("checkpoint.json").exists() {
            WorldSave::open(folder.0.clone(), blocks)
                .expect("reopen the cottage")
        } else {
            let level = Level::builder()
                .name("Cottage".into())
                .seed(147_486)
                .spawn(Some(FLOOR.to_array()))
                .build();
            WorldSave::create(folder.0.clone(), &level, blocks)
                .expect("new cottage save")
        };
        let mut settings = config();
        settings.save = Some(save);
        settings.view_radius = 2;
        Self::connect(rules, settings, FLOOR)
    }

    /// Read both live baselines, including the separately decoded network column.
    fn check_posts(&mut self, expected: BlockId) {
        for cell in POSTS {
            let (pos, local) = ChunkPos::from_world(cell);
            let contains = |e: &ClientEvent| baseline_at(e, pos).is_some();
            for event in [
                self.host.take(|| self.app.update(), contains),
                self.guest.take(|| self.app.update(), contains),
            ] {
                assert_eq!(
                    baseline_at(&event, pos)
                        .expect("matching column")
                        .2
                        .get(local),
                    expected
                );
            }
        }
    }

    /// Stage only player transforms. The test never places support blocks or grants items.
    fn stand_at(&mut self, [actor, observer]: [IVec3; 2]) {
        let world = self.app.world_mut();
        for (mut player, mut transform) in world
            .query::<(&mut ServerPlayer, &mut Transform)>()
            .iter_mut(world)
        {
            let at = if player.id.as_str() == "observer" {
                observer
            } else {
                actor
            };
            player.motion.position = at.as_vec3() + Vec3::new(0.5, 0., 0.5);
            player.motion.velocity = Vec3::ZERO;
            transform.translation = player.motion.position;
        }
    }

    /// No extra ground stacks, inventories or loot may appear during unloading or recovery.
    fn check_logs(&mut self, [actor, observer]: [u8; 2]) {
        let world = self.app.world_mut();
        let log = world
            .resource::<voxel_assets::Items>()
            .0
            .by_name(&"horizon:oak_log".parse().expect("log name"))
            .expect("placed oak log item");
        let mut players = world.query::<&ServerPlayer>();
        assert_eq!(players.iter(world).count(), 2);
        for p in players.iter(world) {
            let n = if p.id.as_str() == "observer" {
                observer
            } else {
                actor
            };
            let held = p
                .inventory
                .as_ref()
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>();
            let expected =
                (n > 0).then(|| voxel_inventory::ItemStack::new(log, n));
            assert_eq!(
                held.as_slice(),
                expected.as_slice(),
                "{}",
                p.id.as_str()
            );
        }
        assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 0);
    }
}

/// A host and a QUIC guest each take one real post. Only one is reused in a different cell.
#[test]
fn dismantling_and_rebuilding_survive_unload_and_restart() {
    let folder = RecoveryFolder(
        std::env::temp_dir().join(format!("vh-ruin-{}", std::process::id())),
    );
    let mut sim = Simulation::cottage(&folder);
    let log = sim
        .app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .state_by_name("horizon:oak_log[axis=y]")
        .unwrap();
    sim.check_posts(log);
    sim.check_logs([0, 0]);
    let [left, right] = POSTS;
    let start = |p: IVec3| ControlC2S::StartMining {
        cell: p.to_array(),
        expected_state: log.0,
        tool_slot: 0,
    };
    let finish = |p: IVec3| ControlC2S::FinishMining {
        cell: p.to_array(),
        expected_state: log.0,
    };
    sim.host
        .expect_action(&mut sim.app, start(left), left, true);
    sim.guest
        .expect_action(&mut sim.app, start(right), right, true);
    sim.advance(100);
    sim.host
        .expect_action(&mut sim.app, finish(left), left, true);
    sim.guest
        .expect_action(&mut sim.app, finish(right), right, true);
    for p in POSTS {
        sim.delta(p, BlockId::AIR);
    }
    sim.stand_at(POSTS);
    sim.advance(55);
    sim.check_logs([1, 1]);
    // A mined hole and the rest of a natural wall must not become distant landmarks.
    assert!(sim.app.world().resource::<Landmarks>().chunks().is_empty());
    sim.stand_at([FLOOR, FLOOR + IVec3::X]);
    let rebuilt = FLOOR - IVec3::X;
    sim.host.expect_action(
        &mut sim.app,
        ControlC2S::PlaceBlock {
            target_cell: (rebuilt - IVec3::Y).to_array(),
            face: Face::Up.index() as u8,
            look_dir: [-1., -1.62, 0.],
            hit_point: [0.5, 1., 0.5],
            block_state: log.0,
            sneaking: false,
        },
        rebuilt,
        true,
    );
    sim.delta(rebuilt, log);
    sim.check_logs([0, 1]);
    sim.stand_at([FLOOR + IVec3::X * 256; 2]);
    let deadline = Instant::now() + Duration::from_secs(15);
    while POSTS.iter().any(|&p| {
        sim.app
            .world()
            .resource::<ChunkMap>()
            .0
            .contains_key(&ChunkPos::from_world(p).0)
    }) {
        assert!(Instant::now() < deadline, "unload original cottage");
        sim.app.update();
    }
    sim.stand_at([FLOOR, FLOOR + IVec3::X]);
    sim.check_posts(BlockId::AIR);
    sim.app.world_mut().trigger(SaveWorld { wait: true });
    sim.app.world_mut().flush();
    assert!(folder.0.join("checkpoint.json").exists());
    drop(sim);
    let mut restored = Simulation::cottage(&folder);
    restored.check_posts(BlockId::AIR);
    restored.check_logs([0, 1]);
    let (pos, local) = ChunkPos::from_world(rebuilt);
    let world = restored.app.world();
    let entity = world.resource::<ChunkMap>().0[&pos];
    assert_eq!(world.get::<ChunkData>(entity).unwrap().0.get(local), log);
}

/// The server must reject a revision-10 world before initializing checkpoints or rewriting it.
#[test]
fn incompatible_world_is_neither_opened_nor_replaced() {
    let rules = fixture_rules();
    let folder = RecoveryFolder(
        std::env::temp_dir()
            .join(format!("vh-pre-ruins-{}", std::process::id())),
    );
    std::fs::create_dir(&folder.0).unwrap();
    let level = Level::builder()
        .name("R10".into())
        .version(5)
        .terrain_revision(10)
        .seed(42)
        .build();
    let bytes = serde_json::to_vec_pretty(&level).unwrap();
    let path = folder.0.join("level.json");
    std::fs::write(&path, &bytes).unwrap();
    let blocks = &rules.blocks.0;
    let err = WorldSave::open(folder.0.clone(), Arc::clone(blocks))
        .err()
        .unwrap();
    assert!(err.to_string().contains("unsupported terrain revision 10"));
    let new = Level::builder().name("R11".into()).seed(42).build();
    assert!(
        WorldSave::create(folder.0.clone(), &new, Arc::clone(blocks)).is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
}

/// Rule identity includes both plan contents and the code revision, including opt-out packs.
#[test]
fn session_identity_covers_ruins_and_the_generator() {
    let mut rules =
        ContentRules::load_dir(&content()).expect("shipped content");
    let original = digest(&rules);
    let mut json: serde_json::Value =
        serde_json::from_str(&rules.worldgen.0).unwrap();
    json["biome_colors"]["plains"]["grass"] = serde_json::json!([0, 0, 0]);
    json["seed"] = 1.into();
    rules.worldgen.0 = json.to_string().into();
    assert_eq!(digest(&rules), original);
    json["ruins"]["bridgehead"][0][0] = "C...S".into();
    rules.worldgen.0 = json.to_string().into();
    assert_ne!(digest(&rules), original);
    // Revision 10 peers used the rules hash directly, even when no plans existed.
    let flat = fixture_rules();
    let previous = ContentDigest::from_registry(
        &flat.blocks.0,
        flat.items.0.iter().map(|i| i.name.to_string()),
    )
    .with_rules(flat.gameplay.for_world(&flat.worldgen));
    assert_ne!(digest(&flat), previous);
}
