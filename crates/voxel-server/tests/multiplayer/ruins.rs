//! Mine a seeded cottage over both transports and reopen the published checkpoint.
use super::{
    authority::{RecoveryFolder, Simulation},
    *,
};
use std::{collections::BTreeMap, fs, sync::Arc};
use voxel_block::{BlockId, Face};
use voxel_chunk::CellEdit;
use voxel_server::ServerPlayer;
use voxel_world::{
    ChunkData, ChunkMap, ChunkRevision, DroppedItem, Landmarks, Level,
    SaveWorld, WorldSave,
};

// TERRAIN_REVISION 14: the staged spawn stands on the floorboards at Y=159. Each
// broken stump is one log tall, on opposite sides of X=0 and across Z=0 from it.
const FLOOR: IVec3 = IVec3::new(-2, 160, -1);
const POSTS: [IVec3; 2] = [IVec3::new(-4, 159, 0), IVec3::new(0, 159, 1)];
// The same seed's chimney hangs two vines below a mossy lintel at the Y=160 seam.
// The hearth is open toward +Z, so the miner stands two cells in front of it.
const LINTEL: IVec3 = IVec3::new(1415, 160, -1561);
const HEARTH: IVec3 = IVec3::new(1415, 158, -1559);

impl Simulation {
    /// Load the normal pack and connect at `spawn` to a generated or dismantled site.
    fn ruin(folder: &RecoveryFolder, spawn: IVec3) -> Self {
        let rules =
            ContentRules::load_dir(&content()).expect("shipped content");
        let blocks = Arc::clone(&rules.blocks.0);
        let save = if folder.0.join("checkpoint.json").exists() {
            WorldSave::open(folder.0.clone(), blocks).expect("reopen the ruin")
        } else {
            let level = Level::builder()
                .name("Cottage".into())
                .seed(147_486)
                .spawn(Some(spawn.to_array()))
                .build();
            WorldSave::create(folder.0.clone(), &level, blocks)
                .expect("new ruin save")
        };
        let mut settings = config();
        settings.save = Some(save);
        settings.view_radius = 2;
        Self::connect(rules, settings, spawn)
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

    /// Stage only player transforms so both ruins and geology retain their natural supports.
    pub(super) fn stand_at(&mut self, [actor, observer]: [IVec3; 2]) {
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
    let mut sim = Simulation::ruin(&folder, FLOOR);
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
    let mut restored = Simulation::ruin(&folder, FLOOR);
    restored.check_posts(BlockId::AIR);
    restored.check_logs([0, 1]);
    let (pos, local) = ChunkPos::from_world(rebuilt);
    let world = restored.app.world();
    let entity = world.resource::<ChunkMap>().0[&pos];
    assert_eq!(world.get::<ChunkData>(entity).unwrap().0.get(local), log);
}

/// Mining the mossy lintel by hand must drop only its two vines across the Y=160 seam.
#[test]
fn breaking_the_lintel_detaches_both_links_across_the_seam() {
    let folder = RecoveryFolder(
        std::env::temp_dir().join(format!("vh-lintel-{}", std::process::id())),
    );
    let mut sim = Simulation::ruin(&folder, HEARTH);
    let lintel = LINTEL;
    let blocks = &sim.app.world().resource::<voxel_assets::Blocks>().0;
    let stone = blocks.state_by_name("mossy_cobblestone").unwrap();
    let vine = blocks
        .state_by_name("veloren_flora[source_sprite=Liana]")
        .unwrap();
    let (duration, harvests) =
        voxel_assets::Tool::breaking(blocks, stone, None);
    assert!(!harvests);
    sim.host.expect_action(
        &mut sim.app,
        ControlC2S::StartMining {
            cell: lintel.to_array(),
            expected_state: stone.0,
            tool_slot: 0,
        },
        lintel,
        true,
    );
    let tick = voxel_core::DayTime::TICK.as_nanos();
    sim.advance(duration.as_nanos().div_ceil(tick) as usize);
    // Anchor both transports to the authoritative lower chunk before removing the lintel.
    let (pos, first) = ChunkPos::from_world(lintel - IVec3::Y);
    let (other, second) = ChunkPos::from_world(lintel - 2 * IVec3::Y);
    assert_eq!(pos, other);
    let world = sim.app.world();
    let entity = world.resource::<ChunkMap>().0[&pos];
    let revision = world.get::<ChunkRevision>(entity).unwrap().0;
    for local in [first, second] {
        assert_eq!(world.get::<ChunkData>(entity).unwrap().0.get(local), vine);
    }
    sim.host.expect_action(
        &mut sim.app,
        ControlC2S::FinishMining {
            cell: lintel.to_array(),
            expected_state: stone.0,
        },
        lintel,
        true,
    );
    sim.delta(lintel, BlockId::AIR);
    // Take each message once. Filtering by a single edit would hide a missing second link.
    let lower = |event: &ClientEvent| {
        matches!(
            event,
            ClientEvent::Stream(StreamS2C::ChunkDelta(d))
                if d.pos == pos.0.to_array()
        )
    };
    for (peer, event) in [
        ("host", sim.host.take(|| sim.app.update(), lower)),
        ("guest", sim.guest.take(|| sim.app.update(), lower)),
    ] {
        let ClientEvent::Stream(StreamS2C::ChunkDelta(delta)) = event else {
            unreachable!("matched the lower chunk delta");
        };
        assert_eq!(delta.base_rev, revision, "{peer}");
        assert_eq!(delta.new_rev, revision + 1, "{peer}");
        for local in [first, second] {
            let edit = (local.index() as u16, CellEdit::Set(BlockId::AIR));
            assert!(
                delta.edits.contains(&edit),
                "{peer} missing {edit:?} in {delta:?}"
            );
        }
    }
    let world = sim.app.world_mut();
    assert_eq!(world.get::<ChunkRevision>(entity).unwrap().0, revision + 1);
    for local in [first, second] {
        assert_eq!(
            world.get::<ChunkData>(entity).unwrap().0.get(local),
            BlockId::AIR
        );
    }
    let item = world
        .resource::<voxel_assets::Items>()
        .0
        .block_drop(vine)
        .unwrap();
    let mut count = 0;
    for drop in world.query::<&DroppedItem>().iter(world) {
        assert_eq!(drop.stack().item, item);
        count += drop.stack().count;
    }
    assert_eq!(count, 2);
}

impl RecoveryFolder {
    /// Share a byte-level snapshot of every file and directory with cold-open fault tests.
    pub(super) fn file_tree(
        &self,
    ) -> std::io::Result<BTreeMap<PathBuf, Option<blake3::Hash>>> {
        let mut paths = vec![PathBuf::new()];
        let mut tree = BTreeMap::new();
        while let Some(dir) = paths.pop() {
            for entry in fs::read_dir(self.0.join(&dir))? {
                let entry = entry?;
                let path = dir.join(entry.file_name());
                let kind = entry.file_type()?;
                let hash = if kind.is_dir() {
                    paths.push(path.clone());
                    None
                } else if kind.is_file() {
                    Some(blake3::hash(&fs::read(entry.path())?))
                } else if kind.is_symlink() {
                    // Snapshot the link itself without walking a second copy of the target.
                    let target = fs::read_link(entry.path())?;
                    Some(blake3::hash(target.as_os_str().as_encoded_bytes()))
                } else {
                    return Err(std::io::Error::other(format!(
                        "unexpected save entry {}",
                        path.display()
                    )));
                };
                tree.insert(path, hash);
            }
        }
        Ok(tree)
    }
}

/// Older terrain remains untouched even with the current schema and a published checkpoint.
#[test]
fn incompatible_world_is_neither_opened_nor_replaced() {
    let rules = fixture_rules();
    let blocks = &rules.blocks.0;
    let new = Level::builder().name("Replacement".into()).seed(42).build();
    // Isolate storage and terrain compatibility, including a real pre-inventory manifest.
    // TERRAIN_REVISION 14 and format 8 are current. Format 7 with revision 14 is an
    // older schema on current terrain, and format 8 with revision 13 the reverse.
    for (version, revision, published) in [
        (1, 0, false),
        (6, 13, true),
        (6, 13, false),
        (7, 14, true),
        (7, 14, false),
        (5, 10, false),
        (5, 11, false),
        (6, 12, false),
        (6, 12, true),
        (7, 12, false),
        (7, 12, true),
        (8, 13, false),
        (8, 13, true),
    ] {
        let folder =
            RecoveryFolder::private(&format!("ruins-r{revision}-{published}"));
        let level = Level::builder()
            .name(format!("R{revision}"))
            .version(version)
            .terrain_revision(revision)
            .seed(42)
            .build();
        if version == 1 {
            // The first format had neither the current schema nor a terrain revision.
            fs::write(
                folder.0.join("level.json"),
                br#"{"version":1,"name":"Early","seed":42,"created":0,"last_played":1}"#,
            ).unwrap();
        } else if version == 5 {
            fs::write(
                folder.0.join("level.json"),
                serde_json::to_vec_pretty(&level).unwrap(),
            )
            .unwrap();
        } else {
            let mut save =
                WorldSave::create(folder.0.clone(), &new, Arc::clone(blocks))
                    .unwrap();
            if published {
                let entities =
                    fs::read(folder.0.join("entities.json")).unwrap();
                save.commit_checkpoint(&level, &entities, &default())
                    .unwrap();
                if version == 6 {
                    // Format six had no region inventory. The authoritative header must
                    // still yield a version diagnostic before requiring the new field.
                    let mut manifest: serde_json::Value =
                        save.read_json("checkpoint.json").unwrap().unwrap();
                    manifest.as_object_mut().unwrap().remove("regions");
                    save.write_json("checkpoint.json", &manifest).unwrap();
                }
                // A current listing must not hide an incompatible authoritative generation.
                save.write_json("level.json", &new).unwrap();
                fs::write(
                    folder.0.join("checkpoints/working/keep"),
                    b"unpublished",
                )
                .unwrap();
            } else {
                save.write_json("level.json", &level).unwrap();
            }
        }
        let before = folder.file_tree().unwrap();
        let error = WorldSave::open(folder.0.clone(), Arc::clone(blocks))
            .err()
            .expect("incompatible world was accepted")
            .to_string();
        if version < 8 {
            assert!(
                error.contains(&format!(
                    "unsupported world format {version}, expected 8"
                )),
                "{error}"
            );
        } else {
            assert!(!error.contains("unsupported world format"), "{error}");
        }
        assert_eq!(
            error.contains(&format!("unsupported terrain revision {revision}")),
            (1..14).contains(&revision),
            "{error}"
        );
        assert!(
            error.contains("No automatic migration")
                && error.contains("Original files kept"),
            "{error}"
        );
        assert_eq!(folder.file_tree().unwrap(), before);
        assert!(
            WorldSave::create(folder.0.clone(), &new, Arc::clone(blocks))
                .is_err()
        );
        let after = folder.file_tree().unwrap();
        assert_eq!(after, before);
    }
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
    // A disagreement about even one optional tower stone changes the seeded baseline.
    let mut tower = json.clone();
    tower["ruins"]["watchtower"][0][0] = "R.GC.RG..".into();
    rules.worldgen.0 = tower.to_string().into();
    assert_ne!(digest(&rules), original);
    // A valid alternate rubble placement must change the gameplay digest.
    json["ruins"]["bridgehead"][0][0] = "C...G".into();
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
