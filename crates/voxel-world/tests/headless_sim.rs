//! Streaming, edit publication and persistence without the client plugins.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{ecs::system::RunSystemOnce, prelude::*, state::app::StatesPlugin};
use voxel_assets::{Blocks, ContentRules};
use voxel_block::BlockId;
use voxel_chunk::{CellEdit, ChunkPos};
use voxel_core::{GameState, WorldSeed};
use voxel_world::{
    ChunkData, ChunkEdited, ChunkMap, ChunkRevision, Level, NeedsMesh,
    SaveWorld, StreamingAnchor, StreamingConfig, Unsaved, VoxelWorld,
    VoxelWorldPlugin, WorldSave,
};

/// TERRAIN_REVISION 14 on the shipping seed. The first link hangs one cell below its
/// cherry leaf support, on the other side of a vertical chunk boundary, and the
/// three-link chain ends on a ground plant. The shared canopy fixture no longer reaches
/// a ground plant, and no seam-supported four-link chain does within 4096 blocks of
/// the origin in this revision.
const LIANA_TOP: IVec3 = IVec3::new(1897, 223, 3438);

/// Creates a world with no asset server, graphics resources or client systems.
fn headless_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin))
        .insert_resource(
            StreamingConfig::builder()
                .radius(2)
                .unload_margin(0)
                .max_in_flight(16)
                .build(),
        )
        .insert_resource(WorldSeed(7));
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
    // Use the local fixture for bounded streaming and checkpoint tests.
    let mut rules =
        ContentRules::load_dir(&root).expect("compile shipped rules");
    rules.worldgen.0 =
        include_str!("../../voxel-worldgen/tests/fixtures/flat.json").into();
    rules.insert(app.world_mut());
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::InGame);
    app
}

/// Advances the simulation until the requested chunks contain data.
fn await_chunks(app: &mut App, positions: &[ChunkPos]) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        app.update();
        let world = app.world();
        let map = &world.resource::<ChunkMap>().0;
        if positions.iter().all(|pos| {
            map.get(pos)
                .is_some_and(|&entity| world.get::<ChunkData>(entity).is_some())
        }) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "chunks did not load: {positions:?}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Distant anchors load independently and the last anchor's removal empties the queue.
#[test]
fn streaming_keeps_the_union_of_active_anchors() {
    let mut app = headless_app();
    let (a, b) = (IVec3::new(0, 64, 0), IVec3::new(320, 64, 0));
    let [a_entity, b_entity] = [a, b].map(|eye| {
        app.world_mut()
            .spawn((
                StreamingAnchor,
                Transform::from_translation(eye.as_vec3()),
            ))
            .id()
    });
    let [near_a, near_b] = [a, b].map(|eye| ChunkPos::from_world(eye).0);
    let a_neighbor = ChunkPos(near_a.0 + IVec3::X);
    let b_neighbor = ChunkPos(near_b.0 + IVec3::X);
    await_chunks(&mut app, &[near_a, a_neighbor, near_b, b_neighbor]);
    assert!(app.world_mut().despawn(a_entity));
    app.update();
    let map = &app.world().resource::<ChunkMap>().0;
    assert!(!map.contains_key(&near_a));
    assert!(!map.contains_key(&a_neighbor));
    assert!(map.contains_key(&near_b));
    assert!(map.contains_key(&b_neighbor));

    assert!(app.world_mut().despawn(b_entity));
    app.update();
    let world = app.world();
    assert!(world.resource::<ChunkMap>().0.is_empty());
}

/// A private save directory, removed after the test.
struct SaveFolder(PathBuf);

impl SaveFolder {
    /// Claim a fresh directory before opening the save so cleanup can only touch our fixture.
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("test clock after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("voxel-headless-{}-{unique}", std::process::id()));
        std::fs::create_dir(&path).expect("unique test save");
        Self(path)
    }
}

impl Drop for SaveFolder {
    /// Removes files even when a test assertion fails.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A committed edit emits the exact new block and revision, and survives reopening the world.
#[test]
fn committed_delta_persists_in_a_fresh_app() {
    let folder = SaveFolder::new();
    let cell = IVec3::new(322, 240, 2);
    let (pos, local) = ChunkPos::from_world(cell);
    let mut app = headless_app();
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    let level = Level::builder()
        .name("headless save".into())
        .seed(7)
        .build();
    app.insert_resource(
        WorldSave::create(folder.0.clone(), &level, registry)
            .expect("create world save"),
    );
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    await_chunks(&mut app, &[pos]);

    let world = app.world_mut();
    let entity = world.resource::<ChunkMap>().0[&pos];
    let revision = *world.get::<ChunkRevision>(entity).unwrap();
    let mut edits = world
        .resource::<Messages<ChunkEdited>>()
        .get_cursor_current();
    // Repeat the same write to verify that a no-op emits no additional revision.
    let previous = world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            (
                terrain.set_block(cell, stone),
                terrain.set_block(cell, stone),
            )
        })
        .expect("run edit system");
    assert_eq!(previous, (Ok(BlockId::AIR), Ok(stone)));
    let expected = ChunkRevision(revision.0 + 1);
    assert_eq!(world.get::<ChunkRevision>(entity), Some(&expected));
    assert!(world.get::<NeedsMesh>(entity).is_some());
    assert!(world.get::<Unsaved>(entity).is_some());
    let published: Vec<_> = edits
        .read(world.resource::<Messages<ChunkEdited>>())
        .collect();
    assert_eq!(published.len(), 1);
    let delta = published.first().unwrap();
    assert_eq!(
        (delta.pos, delta.rev, delta.edits.as_slice()),
        (pos, expected, &[(local, CellEdit::Set(stone))][..])
    );

    world.trigger(SaveWorld { wait: true });
    world.flush();
    assert!(world.get::<Unsaved>(entity).is_none());
    drop(app);

    let mut restored = headless_app();
    let registry = Arc::clone(&restored.world().resource::<Blocks>().0);
    restored.insert_resource(
        WorldSave::open(folder.0.clone(), registry).expect("reopen world save"),
    );
    restored
        .world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    await_chunks(&mut restored, &[pos]);
    let world = restored.world();
    let entity = world.resource::<ChunkMap>().0[&pos];
    assert_eq!(world.get::<ChunkData>(entity).unwrap().0.get(local), stone);
}

/// A support edit batches two writes within a chunk and sends distinct revisions across a seam.
#[test]
fn propagated_support_edits_publish_each_changed_chunk_once() {
    let mut app = headless_app();
    let cell = IVec3::new(5, 223, 5);
    let (below, _) = ChunkPos::from_world(cell);
    let (above, _) = ChunkPos::from_world(cell + IVec3::Y);
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    await_chunks(&mut app, &[below, above]);

    let world = app.world_mut();
    let registry = &world.resource::<Blocks>().0;
    let state =
        |name| registry.default_state(registry.block_by_name(name).unwrap());
    let (stone, plant) = (state("stone"), state("poppy"));
    // The first pair straddles a seam. The second pair is two cells within one chunk.
    for support in [cell, cell + IVec3::new(2, -1, 0)] {
        let flower = support + IVec3::Y;
        world
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                terrain.set_block(support, stone).expect("place support");
                terrain
                    .set_block(flower, plant)
                    .expect("place supported plant");
            })
            .unwrap();
        let journal = world.resource::<Messages<ChunkEdited>>();
        let mut cursor = journal.get_cursor_current();
        let (support_pos, support_local) = ChunkPos::from_world(support);
        let (flower_pos, flower_local) = ChunkPos::from_world(flower);
        let map = &world.resource::<ChunkMap>().0;
        let (support_entity, flower_entity) =
            (map[&support_pos], map[&flower_pos]);
        let support_rev = world.get::<ChunkRevision>(support_entity).unwrap().0;
        let flower_rev = world.get::<ChunkRevision>(flower_entity).unwrap().0;
        world
            .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                terrain
                    .set_block(support, BlockId::AIR)
                    .expect("remove support");
            })
            .unwrap();
        let entries: Vec<_> = cursor
            .read(world.resource::<Messages<ChunkEdited>>())
            .map(|edit| (edit.pos, edit.rev, edit.edits.as_slice()))
            .collect();
        let support_edit = (support_local, CellEdit::Set(BlockId::AIR));
        let flower_edit = (flower_local, CellEdit::Set(BlockId::AIR));
        if support_pos == flower_pos {
            assert_eq!(
                entries,
                [(
                    support_pos,
                    ChunkRevision(support_rev + 1),
                    &[support_edit, flower_edit][..]
                )]
            );
        } else {
            assert_eq!(
                entries,
                [
                    (
                        support_pos,
                        ChunkRevision(support_rev + 1),
                        &[support_edit][..]
                    ),
                    (
                        flower_pos,
                        ChunkRevision(flower_rev + 1),
                        &[flower_edit][..]
                    ),
                ]
            );
        }
    }
}

/// Offline records retain their original paths until replaced, while stale data is pruned.
#[test]
fn checkpoint_retains_only_referenced_files() {
    use std::{collections::BTreeMap, fs};
    use voxel_core::PlayerId;
    let app = headless_app();
    let blocks = Arc::clone(&app.world().resource::<Blocks>().0);
    let level = Level::builder().name("Generation".into()).seed(7).build();
    let dir = SaveFolder::new();
    let mut save =
        WorldSave::create(dir.0.clone(), &level, Arc::clone(&blocks))
            .expect("create");
    let first = PlayerId::local();
    let second = PlayerId::new("guest").expect("id");
    // The wildlife and region inventories must both be explicit, even in an empty arena.
    let entities =
        br#"{"chests":[],"furnaces":[],"drops":[],"animals":[],"fluid_ticks":[]}"#;
    let both = BTreeMap::from([
        (first.clone(), b"1".to_vec()),
        (second.clone(), b"2".to_vec()),
    ]);
    assert_eq!(
        save.commit_checkpoint(&level, entities, &both)
            .expect("first"),
        1
    );
    let manifest = dir.0.join("checkpoint.json");
    let original = fs::read(&manifest).unwrap();
    let mut data: serde_json::Value =
        serde_json::from_slice(&original).unwrap();
    assert_eq!(
        data.as_object_mut().unwrap().remove("regions"),
        Some(serde_json::json!({}))
    );
    // An omitted inventory must never be interpreted as an empty one.
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    let error = WorldSave::open(dir.0.clone(), Arc::clone(&blocks))
        .err()
        .expect("missing inventory was accepted")
        .to_string();
    assert!(error.contains("g1") && error.contains("regions"), "{error}");
    fs::write(&manifest, original).unwrap();
    let changed = BTreeMap::from([(first.clone(), b"3".to_vec())]);
    // Fail after staging all generation files but before replacing the manifest.
    let temp_manifest = dir.0.join("checkpoint.json.tmp");
    fs::create_dir(&temp_manifest).expect("block publication");
    save.commit_checkpoint(&level, entities, &changed)
        .expect_err("blocked manifest must fail");
    assert_eq!(
        save.read_player_checkpoint::<u8>(&first)
            .expect("old record"),
        Some(1)
    );
    fs::remove_dir(&temp_manifest).expect("allow retry");
    assert_eq!(
        save.commit_checkpoint(&level, entities, &changed)
            .expect("second"),
        2
    );
    let old = dir.0.join("checkpoints/g1");
    assert!(old.join("players/guest.json").is_file());
    assert!(!old.join("players/local.json").exists());
    assert!(!old.join("level.json").exists());
    assert!(!old.join("regions").exists());
    drop(save);
    fs::write(dir.0.join("level.json"), b"stale listing")
        .expect("stale mirror");
    let mut save =
        WorldSave::open(dir.0.clone(), blocks).expect("restore manifest");
    assert_eq!(
        save.read_player_checkpoint::<u8>(&second).expect("offline"),
        Some(2)
    );
    assert_eq!(
        save.read_player_checkpoint::<u8>(&first).expect("online"),
        Some(3)
    );
    save.commit_checkpoint(&level, entities, &both)
        .expect("replace both");
    assert!(!old.exists());
}

/// Teleports must leave time for new terrain, even if the old view has thousands of layers.
#[test]
fn teleport_reclaims_in_batches_and_rechecks_the_return_view() {
    let mut app = headless_app();
    let anchor = app
        .world_mut()
        .spawn((StreamingAnchor, Transform::default()))
        .id();
    app.update();
    let mut old = Vec::new();
    for x in 10..50 {
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let pos = ChunkPos(IVec3::new(x, y, 0));
            let id = app
                .world_mut()
                .spawn((
                    voxel_world::ChunkCoord(pos),
                    ChunkData(Arc::new(voxel_chunk::Chunk::Uniform(
                        BlockId::AIR,
                    ))),
                    voxel_world::Edited,
                ))
                .id();
            app.world_mut().resource_mut::<ChunkMap>().0.insert(pos, id);
            old.push((pos, id));
        }
    }
    move_eye(&mut app, anchor, Vec3::X * 32000.);
    app.update();
    let chunks = &app.world().resource::<ChunkMap>().0;
    assert!(
        chunks.contains_key(&ChunkPos(IVec3::new(1000, 0, 0))),
        "old terrain blocked the new anchor"
    );
    let survivors = old.iter().filter(|(p, _)| chunks.contains_key(p)).count();
    assert!(
        (1..=app.world().resource::<StreamingConfig>().unloads_per_frame)
            .contains(&(old.len() - survivors)),
        "evicted {} of {} in one update",
        old.len() - survivors,
        old.len()
    );
    let &(returned, id) =
        old.iter().find(|(p, _)| chunks.contains_key(p)).unwrap();
    move_eye(&mut app, anchor, returned.origin().as_vec3());
    for _ in 0..16 {
        app.update();
    }
    let chunks = &app.world().resource::<ChunkMap>().0;
    assert_eq!(
        chunks.get(&returned),
        Some(&id),
        "stale eviction reclaimed a live chunk"
    );
    let cached = &app.world().resource::<voxel_world::EditedChunks>().0;
    for (pos, _) in old {
        assert!(
            chunks.contains_key(&pos) || cached.contains_key(&pos),
            "lost edit at {pos:?}"
        );
        if pos.0.x.abs_diff(returned.0.x) > 4 {
            assert!(!chunks.contains_key(&pos));
        }
    }
}

/// A return to a cached world must not bypass the dispatch limit on the main thread.
#[test]
fn restoring_edited_chunks_has_a_separate_bounded_window() {
    let mut app = headless_app();
    let world = app.world_mut();
    world.spawn((StreamingAnchor, Transform::default()));
    let data = Arc::new(voxel_chunk::Chunk::Uniform(BlockId::AIR));
    for pos in voxel_world::ChunkPlanner::area(ChunkPos::default(), 1.5) {
        world
            .resource_mut::<voxel_world::EditedChunks>()
            .0
            .insert(pos, Arc::clone(&data));
    }
    let limit = world.resource::<StreamingConfig>().max_in_flight;
    app.update();
    let count = app.world().resource::<ChunkMap>().0.len();
    assert!(
        count > limit && count <= voxel_chunk::SkyScan::LAYERS,
        "restored {count} entries with a {limit}-slot worker pool"
    );
    for _ in 0..72 {
        app.update();
        if app
            .world()
            .resource::<voxel_world::EditedChunks>()
            .0
            .is_empty()
        {
            return;
        }
    }
    panic!("cache restoration stopped before the view was ready");
}

/// An injected second failure must recover without ever leaving the active view.
#[test]
fn failed_layer_retries_inside_an_overlapping_view() {
    let mut app = headless_app();
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(50),
    ));
    let anchor = app
        .world_mut()
        .spawn((StreamingAnchor, Transform::default()))
        .id();
    app.update();
    let pos = ChunkPos::default();
    let entity = app.world().resource::<ChunkMap>().0[&pos];
    let failed = bevy::tasks::AsyncComputeTaskPool::get().spawn(async {
        voxel_world::TaskOutcome {
            value: Err("transient failure".to_owned()),
            elapsed: Duration::ZERO,
        }
    });
    app.world_mut()
        .entity_mut(entity)
        .insert((voxel_world::Retries(1), voxel_world::GenTask(failed)));
    app.update();
    app.world_mut()
        .get_mut::<Transform>(anchor)
        .unwrap()
        .translation
        .x = 32.;
    await_chunks(&mut app, &[pos]);
    assert_eq!(app.world().resource::<ChunkMap>().0[&pos], entity);
    assert!(app.world().get::<voxel_world::Retries>(entity).is_none());
}

/// Different radii share one union. Removing a wider view at the same anchor shrinks coverage.
#[test]
fn mixed_views_deduplicate_overlap_and_track_radius_changes() {
    use voxel_world::{ChunkPlanner, StreamingRadius, StreamingStats};
    let mut app = headless_app();
    let mut cfg = app.world_mut().resource_mut::<StreamingConfig>();
    cfg.radius = 12;
    cfg.max_in_flight = 0;
    let origin = ChunkPos::default();
    let second = ChunkPos(IVec3::X * 5);
    let [narrow, wide, _other] =
        [(origin, 1), (origin, 4), (second, 2)].map(|(pos, radius)| {
            app.world_mut()
                .spawn((
                    StreamingAnchor,
                    StreamingRadius(radius),
                    Transform::from_translation(pos.origin().as_vec3()),
                ))
                .id()
        });
    for radius in [4, 1, 6] {
        if radius == 1 {
            assert!(app.world_mut().despawn(wide));
        }
        if radius == 6 {
            app.world_mut()
                .entity_mut(narrow)
                .insert(StreamingRadius(6));
        }
        app.update();
        let union: std::collections::HashSet<_> =
            ChunkPlanner::area(origin, ChunkPlanner::data_radius(radius))
                .chain(ChunkPlanner::area(second, ChunkPlanner::data_radius(2)))
                .collect();
        assert_eq!(
            app.world().resource::<StreamingStats>().queued,
            union.len()
        );
    }
}

/// Count drops by item across stacks, independent of how the drop simulation merged them.
fn dropped(world: &mut World, item: voxel_inventory::Item) -> u32 {
    world
        .query::<&voxel_world::DroppedItem>()
        .iter(world)
        .map(|drop| drop.stack())
        .filter(|stack| stack.item == item)
        .map(|stack| u32::from(stack.count))
        .sum()
}

/// Move the existing anchor without creating another streaming subscription.
fn move_eye(app: &mut App, eye: Entity, position: Vec3) {
    app.world_mut()
        .get_mut::<Transform>(eye)
        .expect("view anchor")
        .translation = position;
}

/// Removing a grass block at a chunk seam must drop the actual flower exactly once.
#[test]
fn breaking_a_holder_drops_the_supported_species_across_chunks() {
    use voxel_world::{DroppedItem, EditError, ReadVoxels};
    let mut app = headless_app();
    let holder = IVec3::new(3, 223, 2);
    let plant = holder + IVec3::Y;
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::from_translation(holder.as_vec3()),
    ));
    await_chunks(
        &mut app,
        &[
            ChunkPos::from_world(holder).0,
            ChunkPos::from_world(plant).0,
        ],
    );
    let blocks = &app.world().resource::<Blocks>().0;
    let state =
        |name| blocks.default_state(blocks.block_by_name(name).unwrap());
    let grass = state("veloren_grass");
    let flower = blocks
        .with_property(state("veloren_flora"), "source_sprite", "BlueFlower")
        .unwrap();
    let expected = app
        .world()
        .resource::<voxel_assets::Items>()
        .0
        .block_drop(flower)
        .unwrap();
    app.world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(holder, grass).unwrap();
            terrain.set_block(plant, flower).unwrap();
            terrain.set_block(holder, BlockId::AIR).unwrap();
            assert_eq!(terrain.block(plant), Some(BlockId::AIR));
            assert!(matches!(
                terrain.set_block(plant, flower),
                Err(EditError::Unsupported(_))
            ));
        })
        .unwrap();
    let world = app.world_mut();
    let drop = world.query::<&DroppedItem>().single(world).unwrap();
    assert_eq!(drop.stack(), voxel_inventory::ItemStack::new(expected, 1));
    // A session without a save must retain the indirect edit through eviction.
    let above = ChunkPos::from_world(plant).0;
    let anchor = world
        .query_filtered::<Entity, With<StreamingAnchor>>()
        .single(world)
        .unwrap();
    let away = holder + IVec3::X * 512;
    move_eye(&mut app, anchor, away.as_vec3());
    await_chunks(&mut app, &[ChunkPos::from_world(away).0]);
    assert!(!app.world().resource::<ChunkMap>().0.contains_key(&above));
    move_eye(&mut app, anchor, holder.as_vec3());
    await_chunks(&mut app, &[above, ChunkPos::from_world(holder).0]);
    let world = app.world_mut();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(terrain.block(plant), Some(BlockId::AIR));
            terrain.set_block(plant + IVec3::X, grass).unwrap();
        })
        .unwrap();
    assert_eq!(dropped(world, expected), 1);
    // A wrong species must still fail the original single-stack check.
    assert_eq!(world.query::<&DroppedItem>().iter(world).count(), 1);
}

/// Only lianas can extend a liana. Cutting a link or its leaf must detach exactly
/// the remaining dependents, even when the lower half is in another chunk.
#[test]
fn canopy_attachments_break_downward_across_a_chunk_seam() {
    use voxel_world::{EditError, ReadVoxels};
    let mut app = headless_app();
    let leaf = IVec3::new(4, 225, -3);
    let hive = leaf + IVec3::X;
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(leaf.as_vec3())));
    await_chunks(
        &mut app,
        &[leaf, leaf - 3 * IVec3::Y].map(|p| ChunkPos::from_world(p).0),
    );
    let world = app.world_mut();
    let registry = &world.resource::<Blocks>().0;
    let state =
        |name| registry.default_state(registry.block_by_name(name).unwrap());
    let leaves = state("oak_leaves");
    let [liana, nest] = ["Liana", "Beehive"].map(|name| {
        registry
            .with_property(state("veloren_flora"), "source_sprite", name)
            .unwrap()
    });
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            for holder in [leaf, hive] {
                terrain.set_block(holder, leaves).unwrap();
            }
            terrain.set_block(hive - IVec3::Y, nest).unwrap();
            terrain.set_block(leaf - IVec3::Y, liana).unwrap();
            // Neither another hive nor a vine can treat a non-solid hive as a ceiling.
            for (at, sprite) in [(hive, nest), (hive, liana), (leaf, nest)] {
                assert!(matches!(
                    terrain.set_block(at - 2 * IVec3::Y, sprite),
                    Err(EditError::Unsupported(_))
                ));
            }
            for depth in [2, 3] {
                terrain.set_block(leaf - depth * IVec3::Y, liana).unwrap();
            }
            terrain
                .set_block(leaf - 2 * IVec3::Y, BlockId::AIR)
                .unwrap();
            assert_eq!(terrain.block(leaf - IVec3::Y), Some(liana));
            assert_eq!(terrain.block(leaf - 3 * IVec3::Y), Some(BlockId::AIR));
            terrain.set_block(leaf - 2 * IVec3::Y, liana).unwrap();
            for holder in [leaf, hive] {
                terrain.set_block(holder, BlockId::AIR).unwrap();
                for depth in [1, 2] {
                    assert_eq!(
                        terrain.block(holder - depth * IVec3::Y),
                        Some(BlockId::AIR)
                    );
                }
            }
        })
        .unwrap();
    for (id, count) in [(liana, 3), (nest, 1)] {
        let item = world
            .resource::<voxel_assets::Items>()
            .0
            .block_drop(id)
            .unwrap();
        assert_eq!(dropped(world, item), count);
    }
}

/// TERRAIN_REVISION 14. An edited canopy can load before its untouched lower slice. Rejoining the
/// two must detach the original three-link vine and preserve the ground plant.
#[test]
fn generated_liana_rechecks_a_missing_leaf_when_its_chunk_arrives() {
    use voxel_world::{ChunkCoord, ReadVoxels};
    use voxel_worldgen::TerrainGenerator;
    let mut app = headless_app();
    app.update();
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    // Use the shipped settings rather than the flat streaming fixture.
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap();
    let generator = TerrainGenerator::new(
        serde_json::from_str(&rules.worldgen.0).unwrap(),
        &registry,
    )
    .unwrap();
    let leaf = LIANA_TOP + IVec3::Y;
    let (upper, at) = ChunkPos::from_world(leaf);
    let (lower, first) = ChunkPos::from_world(leaf - IVec3::Y);
    assert_ne!(upper, lower);
    let crown = generator.generate(upper);
    let vine = generator.generate(lower);
    let liana = vine.get(first);
    assert_eq!(
        registry.block_of(crown.get(at)).name.path(),
        "cherry_leaves"
    );
    assert_eq!(registry.property(liana, "source_sprite"), Some("Liana"));
    let load = |app: &mut App, pos, chunk| {
        let world = app.world_mut();
        let entity = world
            .spawn((ChunkCoord(pos), ChunkData(Arc::new(chunk))))
            .id();
        world.resource_mut::<ChunkMap>().0.insert(pos, entity);
        app.update();
    };
    load(&mut app, upper, crown);
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(leaf, BlockId::AIR).unwrap();
        })
        .unwrap();
    load(&mut app, lower, vine);
    let world = app.world_mut();
    world
        .run_system_once(move |terrain: VoxelWorld<'_, '_>| {
            for depth in 1..=3 {
                assert_eq!(
                    terrain.block(leaf - depth * IVec3::Y),
                    Some(BlockId::AIR)
                );
            }
            assert!(
                registry
                    .state(terrain.block(leaf - 4 * IVec3::Y).unwrap())
                    .plant
                    .is_some()
            );
        })
        .unwrap();
    let item = world
        .resource::<voxel_assets::Items>()
        .0
        .block_drop(liana)
        .unwrap();
    assert_eq!(dropped(world, item), 3);
}

/// Seams and arbitrary transaction order cannot turn a snowy harvest back into a summer item.
#[test]
fn removing_snow_captures_the_plant_before_either_chunk_changes() {
    use voxel_world::ReadVoxels;
    let mut app = headless_app();
    let floor = IVec3::new(-1, 223, -1);
    let plant = floor + IVec3::Y;
    let positions = [floor, plant].map(|p| ChunkPos::from_world(p).0);
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::from_translation(floor.as_vec3()),
    ));
    await_chunks(&mut app, &positions);
    let world = app.world_mut();
    let blocks = &world.resource::<Blocks>().0;
    let snow = blocks.state_by_name("veloren_snow").unwrap();
    let flower = blocks
        .state_by_name("veloren_flora[source_sprite=RedFlower]")
        .unwrap();
    let items = &world.resource::<voxel_assets::Items>().0;
    let summer = items.block_drop(flower).unwrap();
    let winter = items
        .by_name(&"horizon:veloren_flora/redflower/snow".parse().unwrap())
        .unwrap();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(floor, snow).unwrap();
            terrain.set_block(plant, flower).unwrap();
            assert_eq!(
                terrain.registry().property(
                    terrain.view().harvest_state(plant, flower),
                    "season"
                ),
                Some("snow")
            );
            terrain.set_block(floor, BlockId::AIR).unwrap();
            assert_eq!(terrain.block(plant), Some(BlockId::AIR));
        })
        .unwrap();
    assert_eq!(dropped(world, winter), 1);
    assert_eq!(dropped(world, summer), 0);
}

/// Covers mutate only their sparse plane, including at a chunk border and on a non-source level.
#[test]
fn underwater_placement_preserves_water_ticks_and_replays_atomically() {
    use voxel_chunk::Chunk;
    use voxel_world::{EditError, FluidTicks, ReadVoxels, RemoteChunks};
    let mut app = headless_app();
    let cell = IVec3::new(-32, 240, 2);
    let (pos, local) = ChunkPos::from_world(cell);
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    await_chunks(&mut app, &[pos]);
    let world = app.world_mut();
    let blocks = world.resource::<Blocks>().clone();
    let species = |name: &str| {
        blocks
            .0
            .state_by_name(&format!("veloren_flora[source_sprite={name}]"))
            .unwrap()
    };
    let seagrass = species("Seagrass");
    let flower = species("PinkFlower");
    for name in [
        "GrassBlue",
        "Reed",
        "SeaweedTemperate",
        "SeaweedTropical",
        "GiantKelp",
        "BullKelp",
        "WavyAlgae",
        "SeaGrapes",
        "Seagrass",
        "StonyCoral",
        "SoftCoral",
        "MermaidsFan",
        "SeaAnemone",
    ] {
        assert!(blocks.0.waterloggable(species(name)), "{name}");
    }
    assert!(!blocks.0.waterloggable(flower));
    let stone = blocks.0.state_by_name("stone").unwrap();
    let water = blocks.0.state_by_name("water[level=3]").unwrap();
    let entity = world.resource::<ChunkMap>().0[&pos];
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    chunk.set(local, water);
    world.get_mut::<ChunkData>(entity).unwrap().0 = Arc::new(chunk);
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(
                terrain.plant_overlay(cell, seagrass),
                Err(EditError::Unsupported(cell))
            );
        })
        .unwrap();
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    chunk.set(local, water);
    chunk.set(ChunkPos::from_world(cell - IVec3::Y).1, stone);
    let initial = Arc::new(chunk);
    world.get_mut::<ChunkData>(entity).unwrap().0 = Arc::clone(&initial);
    let mut edits = world
        .resource::<Messages<ChunkEdited>>()
        .get_cursor_current();
    assert!(!world.resource::<FluidTicks>().pending_near(cell, 0));
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(
                terrain.plant_overlay(cell, flower),
                Err(EditError::InvalidOverlay(cell))
            );
            terrain.plant_overlay(cell, seagrass).unwrap();
            assert_eq!(
                terrain.plant_overlay(cell, seagrass),
                Err(EditError::InvalidOverlay(cell))
            );
            assert_eq!(terrain.block(cell), Some(water));
            assert_eq!(terrain.view().overlay(cell), Some(seagrass));
        })
        .unwrap();
    assert!(!world.resource::<FluidTicks>().pending_near(cell, 0));
    let journal = edits
        .read(world.resource::<Messages<ChunkEdited>>())
        .collect::<Vec<_>>();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].edits, [(local, CellEdit::SetOverlay(seagrass))]);
    let mut peer = World::new();
    peer.init_resource::<ChunkMap>();
    peer.insert_resource(blocks);
    let index = local.index() as u16;
    let mut remote = RemoteChunks(&mut peer);
    // An invalid batch must not dirty the bordering mesh or detach the shared baseline.
    let west = ChunkPos(pos.0 - IVec3::X);
    remote.install_snapshot(
        west,
        ChunkRevision(0),
        Arc::new(Chunk::Uniform(BlockId::AIR)),
    );
    remote.install_snapshot(pos, ChunkRevision(0), Arc::clone(&initial));
    let neighbor = remote.0.resource::<ChunkMap>().0[&west];
    let mirrored = remote.0.resource::<ChunkMap>().0[&pos];
    for entity in [mirrored, neighbor] {
        remote.0.entity_mut(entity).remove::<NeedsMesh>();
    }
    let bad = [
        (0, CellEdit::Set(stone)),
        (index, CellEdit::SetOverlay(flower)),
    ];
    assert!(!remote.apply_delta(pos, ChunkRevision(0), ChunkRevision(1), &bad));
    // A duplicate local index cannot turn a single validated water host into stone.
    let duplicate = [
        (index, CellEdit::Set(stone)),
        (index, CellEdit::SetOverlay(seagrass)),
    ];
    assert!(!remote.apply_delta(
        pos,
        ChunkRevision(0),
        ChunkRevision(1),
        &duplicate
    ));
    for invalid in [
        [(index, CellEdit::Set(stone)), (0, CellEdit::Set(stone))],
        [(0, CellEdit::Set(stone)), (u16::MAX, CellEdit::Set(stone))],
    ] {
        assert!(!remote.apply_delta(
            pos,
            ChunkRevision(0),
            ChunkRevision(1),
            &invalid
        ));
    }
    assert_eq!(
        remote.0.get::<ChunkRevision>(mirrored),
        Some(&ChunkRevision(0))
    );
    assert!(Arc::ptr_eq(
        &remote.0.get::<ChunkData>(mirrored).unwrap().0,
        &initial
    ));
    assert!(remote.0.get::<NeedsMesh>(mirrored).is_none());
    assert!(remote.0.get::<NeedsMesh>(neighbor).is_none());
    let change = [(index, CellEdit::SetOverlay(seagrass))];
    assert!(remote.apply_delta(
        pos,
        ChunkRevision(0),
        ChunkRevision(1),
        &change
    ));
    assert!(!remote.apply_delta(
        pos,
        ChunkRevision(0),
        ChunkRevision(1),
        &change
    ));
    // A real cover update still reaches the neighbor despite identical host states.
    assert!(peer.get::<NeedsMesh>(neighbor).is_some());
    peer.entity_mut(neighbor).remove::<NeedsMesh>();
    let planted = Arc::clone(&peer.get::<ChunkData>(mirrored).unwrap().0);
    assert_eq!(
        peer.get::<ChunkData>(mirrored).unwrap().0,
        world.get::<ChunkData>(entity).unwrap().0
    );

    // Harvest the planted cover across the same seam. Stale requests must not
    // publish a second revision, schedule water, or remove the substrate.
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(terrain.mine_block(cell, water).unwrap(), None);
            assert_eq!(terrain.mine_block(cell, flower).unwrap(), None);
            assert_eq!(
                terrain.mine_block(cell, seagrass).unwrap(),
                Some(seagrass)
            );
            assert_eq!(terrain.mine_block(cell, seagrass).unwrap(), None);
            assert_eq!(terrain.block(cell), Some(water));
            assert_eq!(terrain.block(cell - IVec3::Y), Some(stone));
            assert_eq!(terrain.view().overlay(cell), None);
        })
        .unwrap();
    assert!(!world.resource::<FluidTicks>().pending_near(cell, 0));
    let mut removals = edits.read(world.resource::<Messages<ChunkEdited>>());
    assert_eq!(
        removals.next().unwrap().edits,
        [(local, CellEdit::RemoveOverlay)]
    );
    assert!(removals.next().is_none());
    assert!(RemoteChunks(&mut peer).apply_delta(
        pos,
        ChunkRevision(1),
        ChunkRevision(2),
        &[(index, CellEdit::RemoveOverlay)]
    ));
    assert!(peer.get::<NeedsMesh>(neighbor).is_some());
    assert_eq!(
        peer.get::<ChunkData>(mirrored).unwrap().0,
        world.get::<ChunkData>(entity).unwrap().0
    );
    // A newer full snapshot can restore only the sparse plane at the same seam.
    peer.entity_mut(neighbor).remove::<NeedsMesh>();
    RemoteChunks(&mut peer).install_snapshot(pos, ChunkRevision(3), planted);
    assert!(peer.get::<NeedsMesh>(neighbor).is_some());
}

/// Snapshot rows that the mesher skips must neither mask a solid block nor make water pickable.
#[test]
fn hidden_snapshot_overlays_do_not_replace_the_visible_target() {
    use voxel_chunk::Chunk;
    use voxel_physics::{Ray, VoxelCollider};
    use voxel_world::{ReadVoxels, RemoteChunks};
    let mut app = headless_app();
    let world = app.world_mut();
    let blocks = &world.resource::<Blocks>().0;
    let stone = blocks.state_by_name("stone").unwrap();
    let water = blocks.state_by_name("water").unwrap();
    let grass = blocks
        .state_by_name("veloren_flora[source_sprite=Seagrass]")
        .unwrap();
    let cell = IVec3::new(5, 240, 4);
    let (pos, local) = ChunkPos::from_world(cell);
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    let next = ChunkPos::from_world(cell + IVec3::X).1;
    chunk.set(local, stone);
    chunk.set(next, water);
    // A full baseline can contain legacy rows that ordinary placement would reject.
    let rows = [(local, grass), (next, stone)].into_iter().collect();
    RemoteChunks(world).install_snapshot(
        pos,
        ChunkRevision(1),
        Arc::new(chunk.with_overlays(rows)),
    );
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            let view = terrain.view();
            let ray = Ray {
                origin: cell.as_vec3() + Vec3::new(0.5, 2., 0.5),
                dir: Vec3::NEG_Y,
            };
            let hit = VoxelCollider::new(&view).raycast(ray, 4.).unwrap();
            assert_eq!(view.target_state(hit.cell), Some(stone));
            assert_eq!(hit.point, cell.as_vec3() + Vec3::new(0.5, 1., 0.5));
            assert_eq!(view.target_state(cell + IVec3::X), None);
            assert_eq!(terrain.mine_block(cell, grass).unwrap(), None);
            assert_eq!(
                terrain.mine_block(cell + IVec3::X, stone).unwrap(),
                None
            );
        })
        .unwrap();
}

/// Underwater sprites must have the same picking bounds as their dry pose, without adding collision.
#[test]
fn underwater_selection_respects_the_specimen_and_passes_through_open_water() {
    use voxel_physics::{Ray, SolidQuery, VoxelCollider};
    use voxel_world::ReadVoxels;
    let mut app = headless_app();
    let cell = IVec3::new(-32, 224, 2);
    let (pos, _) = ChunkPos::from_world(cell);
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    await_chunks(&mut app, &[pos, ChunkPos(pos.0 - IVec3::Y)]);
    app.world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            let water =
                terrain.registry().state_by_name("water[level=3]").unwrap();
            let bed = terrain.registry().state_by_name("sand").unwrap();
            terrain.set_block(cell - IVec3::Y, bed).unwrap();
            terrain.set_block(cell + IVec3::Y, water).unwrap();
            let ray = Ray {
                origin: cell.as_vec3() + Vec3::new(0.5, 1.5, 0.5),
                dir: Vec3::NEG_Y,
            };
            for name in ["reed", "veloren_flora[source_sprite=Seagrass]"] {
                let plant = terrain.registry().state_by_name(name).unwrap();
                terrain.set_block(cell, plant).unwrap();
                let dry = terrain.view().selection_boxes(cell).to_vec();
                assert!(!dry.is_empty(), "{name}");
                terrain.set_block(cell, water).unwrap();
                let open = VoxelCollider::new(&terrain.view())
                    .raycast(ray, 4.)
                    .unwrap();
                assert_eq!(open.cell, cell - IVec3::Y);
                terrain.plant_overlay(cell, plant).unwrap();
                let view = terrain.view();
                assert_eq!(view.selection_boxes(cell), dry, "{name}");
                assert!(view.collision_boxes(cell).is_empty());
                let hit = VoxelCollider::new(&view).raycast(ray, 4.).unwrap();
                assert_eq!(hit.cell, cell);
                assert!(hit.point.y > cell.y as f32);
            }
            // This corner lies inside the occupied cell but outside the seagrass model.
            let beside = Ray {
                origin: cell.as_vec3() + Vec3::new(0.95, 1.5, 0.05),
                dir: Vec3::NEG_Y,
            };
            let floor = VoxelCollider::new(&terrain.view())
                .raycast(beside, 4.)
                .unwrap();
            assert_eq!(floor.cell, cell - IVec3::Y);
        })
        .unwrap();
}

/// A single edit can break support on opposite sides. Only the aquatic sprite
/// detaches from its water cell, including on the mirror replaying the delta.
#[test]
fn hanging_and_submerged_sprites_detach_without_removing_water() {
    use voxel_chunk::Chunk;
    use voxel_world::{DroppedItem, RemoteChunks};
    let mut app = headless_app();
    let holder = IVec3::new(4, 228, 3);
    let (pos, local) = ChunkPos::from_world(holder);
    let water_cell = ChunkPos::from_world(holder + IVec3::Y).1;
    let ceiling_cell = ChunkPos::from_world(holder - IVec3::Y).1;
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::from_translation(holder.as_vec3()),
    ));
    await_chunks(&mut app, &[pos]);
    let world = app.world_mut();
    let blocks = &world.resource::<Blocks>().0;
    let state =
        |name| blocks.default_state(blocks.block_by_name(name).unwrap());
    let flora = state("veloren_flora");
    let seagrass = blocks
        .with_property(flora, "source_sprite", "Seagrass")
        .unwrap();
    let hanging = blocks
        .with_property(flora, "source_sprite", "CeilingMushroom")
        .unwrap();
    let water = state("water");
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    chunk.set(local, state("stone"));
    chunk.set(water_cell, water);
    chunk.set(ceiling_cell, hanging);
    let initial = Arc::new(
        chunk.with_overlays([(water_cell, seagrass)].into_iter().collect()),
    );
    let entity = world.resource::<ChunkMap>().0[&pos];
    world.get_mut::<ChunkData>(entity).unwrap().0 = Arc::clone(&initial);
    let mut cursor = world
        .resource::<Messages<ChunkEdited>>()
        .get_cursor_current();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            terrain.set_block(holder, BlockId::AIR).unwrap();
        })
        .unwrap();
    let chunk = &world.get::<ChunkData>(entity).unwrap().0;
    assert_eq!(chunk.get(ceiling_cell), BlockId::AIR);
    assert_eq!(chunk.get(water_cell), water);
    assert!(chunk.visuals().is_none());
    let mut peer = World::new();
    peer.init_resource::<ChunkMap>();
    RemoteChunks(&mut peer).install_snapshot(pos, ChunkRevision(0), initial);
    let edits: Vec<_> = cursor
        .read(world.resource::<Messages<ChunkEdited>>())
        .flat_map(|event| &event.edits)
        .map(|&(p, edit)| (p.index() as u16, edit))
        .collect();
    assert_eq!(edits.len(), 3);
    assert!(
        edits.contains(&(water_cell.index() as u16, CellEdit::RemoveOverlay))
    );
    assert!(RemoteChunks(&mut peer).apply_delta(
        pos,
        ChunkRevision(0),
        ChunkRevision(1),
        &edits
    ));
    let mirrored = peer.resource::<ChunkMap>().0[&pos];
    assert_eq!(&peer.get::<ChunkData>(mirrored).unwrap().0, chunk);
    let items = &world.resource::<voxel_assets::Items>().0;
    let expected = [hanging, seagrass].map(|id| items.block_drop(id).unwrap());
    let actual: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .map(|d| d.stack().item)
        .collect();
    assert_eq!(actual.len(), 2);
    assert!(expected.iter().all(|i| actual.contains(i)));
}

/// A missing neighbor during the break defers a support check until that layer arrives.
#[test]
fn late_flower_layer_rechecks_an_already_removed_holder() {
    use voxel_chunk::Chunk;
    use voxel_world::{ChunkCoord, DroppedItem, ReadVoxels};
    let mut app = headless_app();
    app.update();
    let blocks = &app.world().resource::<Blocks>().0;
    let state =
        |name| blocks.default_state(blocks.block_by_name(name).unwrap());
    let flower = blocks
        .with_property(state("veloren_flora"), "source_sprite", "BlueFlower")
        .unwrap();
    let grass = state("grass");
    let holder = IVec3::new(1, 223, 2);
    let above = holder + IVec3::Y;
    let load = |app: &mut App, cell: IVec3, id| {
        let (pos, p) = ChunkPos::from_world(cell);
        let mut chunk = Chunk::Uniform(BlockId::AIR);
        chunk.set(p, id);
        let entity = app
            .world_mut()
            .spawn((ChunkCoord(pos), ChunkData(Arc::new(chunk))))
            .id();
        app.world_mut()
            .resource_mut::<ChunkMap>()
            .0
            .insert(pos, entity);
        app.update();
    };
    load(&mut app, holder, grass);
    app.world_mut()
        .run_system_once(move |mut t: VoxelWorld<'_, '_>| {
            t.set_block(holder, BlockId::AIR)
        })
        .unwrap()
        .unwrap();
    load(&mut app, above, flower);
    let world = app.world_mut();
    assert_eq!(
        world
            .run_system_once(move |t: VoxelWorld<'_, '_>| t.block(above))
            .unwrap(),
        Some(BlockId::AIR)
    );
    let dropped = world.query::<&DroppedItem>().single(world).unwrap().stack();
    assert_eq!(
        Some(dropped.item),
        world.resource::<voxel_assets::Items>().0.block_drop(flower)
    );
}

/// Saved species require their full item identities. A family is not an item.
#[test]
fn saved_stacks_require_the_species_name() {
    use voxel_world::{ItemNames, SavedStack};
    let app = headless_app();
    let names = ItemNames(&app.world().resource::<voxel_assets::Items>().0);
    for (family, species) in
        [("veloren_decor", "anvil"), ("veloren_flora", "shortgrass")]
    {
        let old = SavedStack {
            item: format!("horizon:{family}"),
            count: 3,
            components: default(),
        };
        assert!(names.load(&old).is_none());
        let unqualified = SavedStack {
            item: format!("{family}/{species}"),
            ..old
        };
        assert!(names.load(&unqualified).is_none());
        let saved = SavedStack {
            item: format!("horizon:{family}/{species}"),
            ..old
        };
        let stack = names.load(&saved).unwrap();
        assert_eq!(names.save(stack), Some(saved));
    }
}

/// Pump asynchronous landmark surveys until the observed authoritative revision is installed.
fn await_landmark(
    app: &mut App,
    pos: ChunkPos,
    solid_count: u32,
    lamp_count: u32,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        app.update();
        let landmarks = app.world().resource::<voxel_world::Landmarks>();
        let cells = landmarks
            .chunks()
            .get(&pos)
            .map_or(&[][..], |chunk| chunk.cells.as_ref());
        let solids: u32 =
            cells.iter().map(|cell| cell.solids.bits.count_ones()).sum();
        let lamps: u32 =
            cells.iter().map(|cell| cell.lights.bits.count_ones()).sum();
        // An empty index can mean a survey has not finished yet.
        if (solids, lamps) == (solid_count, lamp_count)
            && app
                .world()
                .resource::<voxel_world::LandmarkJobs>()
                .is_idle()
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "landmark at {pos:?} has {solids} blocks, {lamps} lights"
        );
        std::thread::yield_now();
    }
}

/// A far-only restart must see the saved tower, then forget a demolition even
/// when another survey completed between the two edits and the reload.
#[test]
fn landmarks_follow_live_edits_unload_and_distant_save_recovery() {
    let folder = SaveFolder::new();
    let cell = IVec3::new(-321, 240, 3);
    let (pos, _) = ChunkPos::from_world(cell);
    let mut app = headless_app();
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    let lamp = registry.default_state(registry.block_by_name("lamp").unwrap());
    let level = Level::builder().name("landmark".into()).seed(7).build();
    app.insert_resource(
        WorldSave::create(folder.0.clone(), &level, Arc::clone(&registry))
            .unwrap(),
    );
    let eye = app
        .world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())))
        .id();
    await_chunks(&mut app, &[pos]);
    let edit = |app: &mut App, first, second| {
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, first).unwrap();
                world.set_block(cell + IVec3::Y, second).unwrap();
            })
            .unwrap();
    };
    edit(&mut app, stone, lamp);
    await_landmark(&mut app, pos, 2, 1);
    // Invalidate an in-flight write before polling its result.
    edit(&mut app, lamp, lamp);
    app.update();
    edit(&mut app, stone, stone);
    await_landmark(&mut app, pos, 2, 0);
    edit(&mut app, stone, lamp);
    // Eviction and saving may happen before the live edit reader first observes the change.
    move_eye(&mut app, eye, Vec3::ZERO);
    await_landmark(&mut app, pos, 2, 1);
    assert!(!app.world().resource::<ChunkMap>().0.contains_key(&pos));
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut().flush();
    drop(app);

    let reopen = || {
        let mut app = headless_app();
        app.insert_resource(
            WorldSave::open(folder.0.clone(), Arc::clone(&registry)).unwrap(),
        );
        let anchor = app
            .world_mut()
            .spawn((StreamingAnchor, Transform::IDENTITY))
            .id();
        (app, anchor)
    };
    let (mut restored, eye) = reopen();
    await_landmark(&mut restored, pos, 2, 1);
    assert!(!restored.world().resource::<ChunkMap>().0.contains_key(&pos));
    // A long trip releases the active summary, then restores it from disk
    // before the camera can enter the full-resolution subscription again.
    move_eye(&mut restored, eye, Vec3::X * 4096.);
    await_landmark(&mut restored, pos, 0, 0);
    move_eye(&mut restored, eye, Vec3::ZERO);
    await_landmark(&mut restored, pos, 2, 1);
    assert!(!restored.world().resource::<ChunkMap>().0.contains_key(&pos));
    move_eye(&mut restored, eye, cell.as_vec3());
    await_chunks(&mut restored, &[pos]);
    edit(&mut restored, BlockId::AIR, BlockId::AIR);
    await_landmark(&mut restored, pos, 0, 0);
    // A second saved lamp proves that the reopened survey window is active.
    let adjacent = cell + IVec3::X * 32;
    let marker = ChunkPos::from_world(adjacent).0;
    await_chunks(&mut restored, &[marker]);
    restored
        .world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(adjacent, lamp).unwrap();
        })
        .unwrap();
    restored.world_mut().trigger(SaveWorld { wait: true });
    restored.world_mut().flush();
    drop(restored);
    let (mut last, _) = reopen();
    await_landmark(&mut last, marker, 1, 1);
    // Wait for the demolished position as well as the positive marker.
    await_landmark(&mut last, pos, 0, 0);
    assert!(
        !last
            .world()
            .resource::<voxel_world::Landmarks>()
            .chunks()
            .contains_key(&pos)
    );
}

/// Mining or changing underground stone must not create a marker above the real surface.
#[test]
fn underground_landmark_candidates_stay_hidden() {
    let mut app = headless_app();
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let lamp = registry.default_state(registry.block_by_name("lamp").unwrap());
    let mut cell = IVec3::new(-19, 0, -7);
    app.world_mut()
        .spawn((StreamingAnchor, Transform::from_translation(cell.as_vec3())));
    app.update();
    cell.y = app
        .world()
        .resource::<voxel_world::Generator>()
        .surface_at(cell.x, cell.z)
        .ground;
    let high = cell + IVec3::Y;
    let (pos, _) = ChunkPos::from_world(high);
    await_chunks(&mut app, &[pos, ChunkPos::from_world(cell).0]);
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, lamp).unwrap();
            world.set_block(high, lamp).unwrap();
        })
        .unwrap();
    await_landmark(&mut app, pos, 1, 1);
    let cells =
        &app.world().resource::<voxel_world::Landmarks>().chunks()[&pos];
    let lamps: Vec<_> = cells
        .cells
        .iter()
        .flat_map(|c| c.light_positions())
        .map(|p| p + pos.origin())
        .collect();
    assert_eq!(lamps, [high]);
}
