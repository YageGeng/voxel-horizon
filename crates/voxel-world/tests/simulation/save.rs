//! Saving the world: chunks reach region files, come back in a new session and are written
//! behind the game when they unload.

use crate::common;

use std::path::PathBuf;
use std::sync::Arc;

use std::time::Duration;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_core::{DayTime, GameState};
use voxel_inventory::{Furnace, FurnaceTimers, ItemComponents, ItemStack};
use voxel_world::{
    Chests, ChunkCoord, ChunkData, ChunkMap, DroppedItem, EditedChunks,
    Furnaces, Generator, Level, ReadVoxels, Retries, SaveWorld, Unsaved,
    VoxelReader, VoxelWorld, WorldSave,
};

/// An empty world folder for one test, removed again when dropped.
struct Folder(PathBuf);

impl Folder {
    /// A fresh folder named after the test.
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir()
            .join(format!("voxel-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    /// A streaming app playing the world in this folder, created on first use.
    fn app(&self) -> App {
        // All save sessions use the same bundled storage identities.
        let mut app = common::test_app(None);
        let registry = Arc::clone(&app.world().resource::<Blocks>().0);
        let save = if self.0.join("level.json").exists() {
            WorldSave::open(self.0.clone(), registry)
        } else {
            let level = Level::builder().name("test".into()).seed(7).build();
            WorldSave::create(self.0.clone(), &level, registry)
        };
        app.insert_resource(save.expect("world opens"));
        app
    }

    // This non-default host sits directly below the natural limonite clue.
    const ORE: IVec3 = IVec3::new(1875, 127, -1263);
    const CLUE: IVec3 = IVec3::new(1875, 142, -1263);

    /// Stream the real deposit with the saved seed so a fallback would visibly refill the hole.
    fn geology(&self) -> App {
        let rules = common::rules();
        let terrain =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .expect("shipped geology");
        let registry = Arc::clone(&rules.blocks.0);
        let save = if self.0.join("level.json").exists() {
            WorldSave::open(self.0.clone(), registry)
        } else {
            let level = Level::builder()
                .name("Limonite".into())
                .seed(terrain.config().seed)
                .build();
            WorldSave::create(self.0.clone(), &level, registry)
        }
        .expect("geology world opens");
        assert_eq!(save.level().seed, 20261128);
        let mut app = common::test_app(None);
        app.insert_resource(terrain)
            .insert_resource(save)
            .insert_resource(TimeUpdateStrategy::ManualDuration(DayTime::TICK));
        common::move_anchor(&mut app, Self::ORE.as_vec3());
        app
    }

    /// Save a partially mined vein and a separate surface edit in the same region.
    fn publish_mine(&self) -> PathBuf {
        let mut app = self.geology();
        load(&mut app, ChunkPos::from_world(Self::ORE).0);
        load(&mut app, ChunkPos::from_world(Self::CLUE).0);
        let clue = get(&mut app, Self::CLUE).expect("natural indicator");
        assert_eq!(
            common::rules().blocks.0.state_name(clue),
            "horizon:ground_limonite_nugget"
        );
        for cell in [Self::ORE, Self::ORE + IVec3::Z] {
            let state = get(&mut app, cell).expect("natural ore");
            assert_eq!(
                common::rules().blocks.0.state_name(state),
                "horizon:ore_limonite[host=shale]"
            );
        }
        set(&mut app, Self::ORE, BlockId::AIR);
        set(&mut app, Self::CLUE, BlockId::AIR);
        app.world_mut().trigger(SaveWorld { wait: true });
        app.world_mut().flush();
        let mut save = app.world_mut().resource_mut::<WorldSave>();
        let level = save.level().clone();
        let entities = std::fs::read(self.0.join("entities.json"))
            .expect("initial entities");
        let generation = save
            .commit_checkpoint(&level, &entities, &default())
            .expect("publish mined layer");
        // The two known slices (58, 3/4, -40) share this 8x8x8 region.
        self.0
            .join(format!("checkpoints/g{generation}/regions/7.0.-5.region"))
    }
}

impl Drop for Folder {
    /// Leaves no files behind.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Older and future layouts are both rejected when opening a world.
#[test]
fn rejects_other_world_formats() {
    let folder = Folder::new("unsupported-format");
    drop(folder.app());
    let path = folder.0.join("level.json");
    let mut level = Level::read(&folder.0).expect("current world format");
    for version in [Level::VERSION - 1, Level::VERSION + 1] {
        level.version = version;
        std::fs::write(&path, serde_json::to_vec(&level).expect("level JSON"))
            .expect("write version fixture");
        assert!(matches!(
            WorldSave::open(
                folder.0.clone(),
                Arc::clone(&common::rules().blocks.0)
            ),
            Err(voxel_world::SaveError::Corrupt(_))
        ));
    }
}

/// Check every entity collection before entering the world, including on the first save.
#[test]
fn incomplete_entities_prevent_opening_the_world() {
    let folder = Folder::new("incomplete-entities");
    drop(folder.app());
    let path = folder.0.join("entities.json");
    let registry = Arc::clone(&common::rules().blocks.0);
    std::fs::write(&path, b"{}").unwrap();
    assert!(matches!(
        WorldSave::open(folder.0.clone(), Arc::clone(&registry)),
        Err(voxel_world::SaveError::Json(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");
    std::fs::remove_file(path).unwrap();
    assert!(matches!(
        WorldSave::open(folder.0.clone(), registry),
        Err(voxel_world::SaveError::Io(_))
    ));
}

/// Entity of the loaded chunk at `pos`.
fn chunk(app: &App, pos: ChunkPos) -> Option<Entity> {
    let entity = *app.world().resource::<ChunkMap>().0.get(&pos)?;
    app.world().get::<ChunkData>(entity).map(|_| entity)
}

/// Updates until the chunk at `pos` has data.
fn load(app: &mut App, pos: ChunkPos) -> Entity {
    assert!(
        common::run_until(app, 5000, |app| chunk(app, pos).is_some()),
        "chunk {pos:?} never loaded"
    );
    chunk(app, pos).expect("loaded")
}

/// The block at `cell`, `None` while unloaded.
fn get(app: &mut App, cell: IVec3) -> Option<BlockId> {
    app.world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.block(cell))
        .expect("reader runs")
}

/// Places `id` at `cell` through the player's edit path.
fn set(app: &mut App, cell: IVec3, id: BlockId) {
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| w.set_block(cell, id))
        .expect("edit runs")
        .expect("edit applies");
}

/// The fixture's default state of block `name`.
fn state(app: &App, name: &str) -> BlockId {
    let registry = &app.world().resource::<Blocks>().0;
    registry.default_state(registry.block_by_name(name).expect("block"))
}

/// The fixture's glass state.
fn glass(app: &App) -> BlockId {
    state(app, "glass")
}

/// Only the edit needs a disk record. The generator reproduces untouched neighbors.
#[test]
fn saved_chunks_come_back_in_a_new_session() {
    let folder = Folder::new("session");
    let cell = IVec3::new(3, 40, 5);
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    let (glass, before) = {
        let mut app = folder.app();
        let entity = load(&mut app, origin);
        assert!(app.world().get::<Unsaved>(entity).is_none());
        let glass = glass(&app);
        set(&mut app, cell, glass);
        let before = app.world().get::<ChunkData>(entity).cloned();
        app.world_mut().trigger(SaveWorld { wait: true });
        app.update();
        assert!(app.world().get::<Unsaved>(entity).is_none());
        (glass, before.expect("data"))
    };
    let mut app = folder.app();
    let entity = load(&mut app, origin);
    assert_eq!(get(&mut app, cell), Some(glass));
    let after = app.world().get::<ChunkData>(entity).expect("data");
    assert_eq!(*after.0, *before.0);
    // Restored data matches its file, so nothing is rewritten.
    assert!(app.world().get::<Unsaved>(entity).is_none());
}

/// A damaged or missing indexed blob must stay pending until its original edit can be read.
#[test]
fn geology_damaged_edit_retries_without_regenerating_ore() {
    use std::io::Read;

    let folder = Folder::new("geology-retry");
    let path = folder.publish_mine();
    let original = std::fs::read(&path).unwrap();
    let mut damaged = original.clone();
    // Format 1 has an eight-byte header and ten-byte (slot, offset, length) entries.
    // The ore is at local chunk (2, 3, 0), slot 194. The surface and any flowing
    // water may occupy later slots, so the last byte of the file is not its checksum.
    assert_eq!(&original[..6], b"VHRG\x01\x00");
    let count = u16::from_le_bytes(original[6..8].try_into().unwrap());
    let (entries, _) =
        original[8..8 + usize::from(count) * 10].as_chunks::<10>();
    let entry = entries
        .iter()
        .find(|bytes| u16::from_le_bytes(bytes[..2].try_into().unwrap()) == 194)
        .expect("indexed ore edit");
    let offset = u32::from_le_bytes(entry[2..6].try_into().unwrap()) as usize;
    let length = u32::from_le_bytes(entry[6..10].try_into().unwrap()) as usize;
    // A numeric-only round trip against the same registry would hide a lost host name.
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&original[offset..offset + length])
        .read_to_end(&mut raw)
        .unwrap();
    let state = b"horizon:ore_limonite[host=shale]";
    let mut name = (state.len() as u16).to_le_bytes().to_vec();
    name.extend_from_slice(state);
    assert!(raw.windows(name.len()).any(|bytes| bytes == name));
    // Damage after the read-only open so the streaming retry path remains under test.
    let mut app = folder.geology();
    damaged[offset + length - 1] ^= 1;
    std::fs::write(&path, &damaged).unwrap();
    let pos = ChunkPos::from_world(Folder::ORE).0;
    for attempt in [2, 3] {
        assert!(
            common::run_until(&mut app, 5000, |app| {
                let world = app.world();
                let map = &world.resource::<ChunkMap>().0;
                let Some(&entity) = map.get(&pos) else {
                    return false;
                };
                assert!(
                    world.get::<ChunkData>(entity).is_none(),
                    "published a layer before recovering its edit"
                );
                assert!(!map.ready(pos.0.xz()));
                world.get::<Retries>(entity).is_some_and(|r| r.0 >= attempt)
            }),
            "missing retry {attempt}"
        );
        if attempt == 2 {
            // Losing a file after indexing is also an error, even though the reader returns None.
            assert_eq!(std::fs::read(&path).unwrap(), damaged);
            std::fs::remove_file(&path).unwrap();
        }
    }
    std::fs::write(&path, original).unwrap();
    let entity = load(&mut app, pos);
    assert!(app.world().get::<Retries>(entity).is_none());
    assert_eq!(get(&mut app, Folder::ORE), Some(BlockId::AIR));
    load(&mut app, ChunkPos::from_world(Folder::CLUE).0);
    assert_eq!(get(&mut app, Folder::CLUE), Some(BlockId::AIR));
    let remaining = get(&mut app, Folder::ORE + IVec3::Z).unwrap();
    assert_eq!(
        common::rules().blocks.0.state_name(remaining),
        "horizon:ore_limonite[host=shale]"
    );
}

/// Time cold WorldSave instances over 4,096 distinct edited terrain slices, excluding generation.
/// Linux also reports the cost and logical reads of unchanged hard-linked publications.
#[test]
#[ignore = "release disk timings for a large edited world"]
fn measured_geology_checkpoint_open() {
    use std::{fs, time::Instant};

    let folder = Folder::new("measured-open");
    let mut app = folder.geology();
    let terrain = app.world().resource::<Generator>().clone();
    let blocks = &common::rules().blocks.0;
    let glass = glass(&app);
    let mut cache = app.world_mut().resource_mut::<EditedChunks>();
    for z in -32..32 {
        for x in -32..32 {
            // Sample one surface layer per column across a 2,048 by 2,048 block footprint.
            let (x, z) = (x * 32 + 16, z * 32 + 16);
            let ground = terrain.surface_at(x, z).ground;
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, ground, z));
            let mut chunk = terrain.generate(pos);
            let edit = if chunk.get(local) == BlockId::AIR {
                glass
            } else {
                BlockId::AIR
            };
            chunk.set(local, edit);
            cache.0.insert(pos, Arc::new(chunk));
        }
    }
    assert_eq!(cache.0.len(), 4096);
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut().flush();
    assert!(app.world().resource::<EditedChunks>().0.is_empty());
    let mut save = app.world_mut().resource_mut::<WorldSave>();
    let level = save.level().clone();
    let entities = fs::read(folder.0.join("entities.json")).unwrap();
    assert_eq!(
        save.commit_checkpoint(&level, &entities, &default())
            .unwrap(),
        1
    );
    drop(app);

    let mut bytes = 0;
    let mut slots = 0;
    let mut files = 0;
    for entry in fs::read_dir(folder.0.join("checkpoints/g1/regions")).unwrap()
    {
        let contents = fs::read(entry.unwrap().path()).unwrap();
        bytes += contents.len();
        slots +=
            usize::from(u16::from_le_bytes(contents[6..8].try_into().unwrap()));
        files += 1;
    }
    assert_eq!(slots, 4096);
    let manifest = fs::metadata(folder.0.join("checkpoint.json"))
        .unwrap()
        .len();
    let mut samples = Vec::new();
    // Reopen from scratch each time without flushing the system-wide filesystem cache.
    for _ in 0..51 {
        let start = Instant::now();
        let opened =
            WorldSave::open(folder.0.clone(), Arc::clone(blocks)).unwrap();
        samples.push(start.elapsed());
        assert_eq!(opened.checkpoint_generation(), Some(1));
    }
    samples.sort_unstable();
    eprintln!(
        "v{} {slots} slots, {files} files, {bytes} bytes, {manifest} manifest bytes, 51 warm-cache opens: p50 {:?}, p95 {:?}",
        Level::VERSION,
        samples[25],
        samples[48]
    );
    // Include writer activation on the first save and check steady-state read amplification.
    #[cfg(target_os = "linux")]
    {
        let reads = || {
            fs::read_to_string("/proc/self/io")
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("rchar: "))
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        let mut writer =
            WorldSave::open(folder.0.clone(), Arc::clone(blocks)).unwrap();
        let mut times = Vec::new();
        let mut volumes = Vec::new();
        for generation in 2..=23 {
            let before = reads();
            let start = Instant::now();
            assert_eq!(
                writer
                    .commit_checkpoint(&level, &entities, &default())
                    .unwrap(),
                generation
            );
            let elapsed = start.elapsed();
            let volume = reads() - before;
            if generation == 2 {
                eprintln!(
                    "g2 (including writer activation): {elapsed:?}, {volume} read chars"
                );
            } else {
                times.push(elapsed);
                volumes.push(volume);
            }
        }
        times.sort_unstable();
        volumes.sort_unstable();
        eprintln!(
            "21 unchanged commits: p50 {:?}, p95 {:?}, rchar p50 {}, p95 {}, max {}",
            times[10], times[19], volumes[10], volumes[19], volumes[20]
        );
    }
}

/// Unflushed edits outrank a real published layer, which in turn outranks the seed.
#[test]
fn geology_unloaded_edits_precede_the_checkpoint() {
    let folder = Folder::new("geology-cache");
    let path = folder.publish_mine();
    let before = std::fs::read(&path).unwrap();
    // A read-only checkpoint prevents the background writer from racing this cache check.
    let mut app = folder.geology();
    let pos = ChunkPos::from_world(Folder::ORE).0;
    load(&mut app, pos);
    assert_eq!(get(&mut app, Folder::ORE), Some(BlockId::AIR));
    let next = Folder::ORE + IVec3::Z;
    let ore = get(&mut app, next).unwrap();
    assert_eq!(
        common::rules().blocks.0.state_name(ore),
        "horizon:ore_limonite[host=shale]"
    );
    set(&mut app, next, BlockId::AIR);
    common::move_anchor(&mut app, (Folder::ORE + IVec3::X * 256).as_vec3());
    assert!(common::run_until(&mut app, 5000, |app| {
        chunk(app, pos).is_none()
            && app.world().resource::<EditedChunks>().0.contains_key(&pos)
    }));
    common::move_anchor(&mut app, Folder::ORE.as_vec3());
    let entity = load(&mut app, pos);
    assert!(app.world().get::<Unsaved>(entity).is_some());
    assert_eq!(get(&mut app, next), Some(BlockId::AIR));
    assert_eq!(std::fs::read(path).unwrap(), before);
    drop(app);
    let mut reopened = folder.geology();
    load(&mut reopened, pos);
    assert_eq!(get(&mut reopened, Folder::ORE), Some(BlockId::AIR));
    assert_eq!(get(&mut reopened, next), Some(ore));
}

/// Quitting the app saves the world: an edit made since the last save comes back.
#[test]
fn quitting_saves_the_world() {
    let folder = Folder::new("quit");
    let cell = IVec3::new(3, 40, 5);
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    let glass = {
        let mut app = folder.app();
        load(&mut app, origin);
        let glass = glass(&app);
        set(&mut app, cell, glass);
        app.world_mut().write_message(AppExit::Success);
        app.update();
        glass
    };
    let mut app = folder.app();
    load(&mut app, origin);
    assert_eq!(get(&mut app, cell), Some(glass));
}

/// Unloaded edits wait for their background write. Untouched neighbors regenerate cleanly.
#[test]
fn unloaded_chunks_are_written_behind() {
    let folder = Folder::new("behind");
    let mut app = folder.app();
    let cell = IVec3::new(3, 40, 5);
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    let neighbor = ChunkPos(IVec3::new(1, 0, 0));
    load(&mut app, origin);
    load(&mut app, neighbor);
    let glass = glass(&app);
    set(&mut app, cell, glass);
    common::move_anchor(&mut app, Vec3::new(4000.0, 40.0, 0.0));
    let written = common::run_until(&mut app, 5000, |app| {
        chunk(app, origin).is_none()
            && app.world().resource::<EditedChunks>().0.is_empty()
    });
    assert!(written, "unloaded chunk never reached the disk");
    common::move_anchor(&mut app, Vec3::ZERO);
    load(&mut app, origin);
    assert_eq!(get(&mut app, cell), Some(glass));
    let untouched = load(&mut app, neighbor);
    assert!(app.world().get::<Unsaved>(untouched).is_none());
}

/// A chunk edited after a save took its snapshot stays unsaved once that write finishes,
/// while the rest of the batch is saved.
#[test]
fn edits_during_a_write_stay_unsaved() {
    let folder = Folder::new("during");
    let mut app = folder.app();
    let edited = load(&mut app, ChunkPos(IVec3::new(0, 1, 0)));
    let untouched = load(&mut app, ChunkPos(IVec3::ZERO));
    // Both chunks need real edits now that freshly generated terrain stays clean.
    let glass = glass(&app);
    set(&mut app, IVec3::new(3, 4, 5), glass);
    set(&mut app, IVec3::new(4, 40, 5), glass);
    app.world_mut().trigger(SaveWorld { wait: false });
    set(&mut app, IVec3::new(3, 40, 5), glass);
    let written = common::run_until(&mut app, 5000, |app| {
        app.world().get::<Unsaved>(untouched).is_none()
    });
    assert!(written, "the queued write never finished");
    assert!(app.world().get::<Unsaved>(edited).is_some());
}

/// A chest's contents, a falling stack and a water tick that had not run yet all come back
/// in a new session, worn tools still worn: the water falls only because its tick was
/// restored.
#[test]
fn chests_stacks_and_fluid_ticks_come_back() {
    let folder = Folder::new("entities");
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    let (chest_cell, water_cell) = (IVec3::new(5, 60, 5), IVec3::new(3, 60, 5));
    let below = water_cell - IVec3::Y;
    {
        let mut app = folder.app();
        // Fluid ticks wait 250 ms; keep the clock from reaching them.
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(1),
        ));
        load(&mut app, origin);
        assert_eq!(get(&mut app, below), Some(BlockId::AIR));
        let chest = state(&app, "chest");
        set(&mut app, chest_cell, chest);
        let water = state(&app, "water");
        set(&mut app, water_cell, water);
        let id = app
            .world_mut()
            .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
                w.open_chest(chest_cell)
            })
            .expect("system runs")
            .expect("chest opens");
        let dirt = common::item(&app, "dirt");
        let pick = common::item(&app, "stone_pickaxe");
        let mut chests = app.world_mut().resource_mut::<Chests>();
        let slots = chests.get_mut(id).expect("chest");
        assert_eq!(slots.insert(ItemStack::new(dirt, 5)), 0);
        assert_eq!(slots.insert(worn(pick, 40)), 0);
        let stack = worn(pick, 12);
        let drop =
            DroppedItem::new(stack, Vec3::new(8.5, 61.0, 5.5), Vec3::ZERO)
                .expect("valid drop");
        app.world_mut()
            .run_system_once(move |mut commands: Commands<'_, '_>| {
                drop.spawn(&mut commands);
            })
            .expect("system runs");
        app.update();
        app.world_mut().trigger(SaveWorld { wait: true });
    }
    let mut app = folder.app();
    load(&mut app, origin);
    let id = app
        .world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.open_chest(chest_cell)
        })
        .expect("system runs")
        .expect("chest opens");
    let dirt = common::item(&app, "dirt");
    let chest = app.world().resource::<Chests>().get(id).expect("chest");
    assert_eq!(chest.stack(0), Some(ItemStack::new(dirt, 5)));
    let pick = common::item(&app, "stone_pickaxe");
    assert_eq!(
        chest.stack(1),
        Some(worn(pick, 40)),
        "the chest kept the wear"
    );
    let stacks = common::run_until(&mut app, 5000, |app| {
        let world = app.world_mut();
        let mut drops = world.query::<&DroppedItem>();
        drops.iter(world).any(|d| d.stack() == worn(pick, 12))
    });
    assert!(stacks, "the saved stack never came back");
    let fell = common::run_until(&mut app, 5000, |app| {
        get(app, below).is_some_and(|id| id != BlockId::AIR)
    });
    assert!(fell, "the restored water tick never ran");
}

/// A furnace saved mid-burn comes back in a new session with its stacks and all four
/// timers, so it carries on where it stopped.
#[test]
fn furnaces_come_back_mid_burn() {
    let folder = Folder::new("furnaces");
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    let cell = IVec3::new(5, 60, 5);
    let timers = FurnaceTimers::builder()
        .lit_time_remaining(700)
        .lit_total_time(1600)
        .cooking_time_spent(90)
        .cooking_total_time(200)
        .build();
    let open = move |app: &mut App| {
        app.world_mut()
            .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
                w.open_furnace(cell)
            })
            .expect("system runs")
            .expect("furnace opens")
    };
    let slots = |app: &App| {
        let [dirt, stone, glass] =
            ["dirt", "stone", "glass"].map(|name| common::item(app, name));
        [
            (Furnace::INGREDIENT, ItemStack::new(dirt, 3)),
            (Furnace::FUEL, ItemStack::new(stone, 2)),
            (Furnace::RESULT, ItemStack::new(glass, 5)),
        ]
    };
    {
        let mut app = folder.app();
        load(&mut app, origin);
        let furnace = state(&app, "furnace");
        set(&mut app, cell, furnace);
        let id = open(&mut app);
        let stacks = slots(&app);
        let mut furnaces = app.world_mut().resource_mut::<Furnaces>();
        let saved = furnaces.get_mut(id).expect("furnace");
        saved.slots = stacks.into_iter().collect();
        saved.timers = timers;
        app.world_mut().trigger(SaveWorld { wait: true });
    }
    let mut app = folder.app();
    load(&mut app, origin);
    let id = open(&mut app);
    let furnace = app.world().resource::<Furnaces>().get(id).expect("furnace");
    for (slot, stack) in slots(&app) {
        assert_eq!(furnace.slots.stack(slot), Some(stack), "slot {slot}");
    }
    assert_eq!(furnace.timers, timers);
}

/// The clock runs on the game ticks, 20 a second, and stands still while stopped; the time
/// of day is saved with the world, and the clock runs on from there when it comes back.
#[test]
fn the_time_of_day_runs_and_comes_back() {
    let folder = Folder::new("daytime");
    let saved = {
        let mut app = folder.app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(250),
        ));
        app.update();
        assert_eq!(app.world().resource::<DayTime>().ticks, DayTime::START);
        app.insert_resource(DayTime {
            ticks: 30_000,
            advance: true,
        });
        for _ in 0..8 {
            app.update();
        }
        // Two seconds, give or take the fixed steps the frames split them into.
        let ticks = app.world().resource::<DayTime>().ticks;
        assert_eq!(ticks, 30_000 + 2 * u64::from(DayTime::TPS));
        app.world_mut().resource_mut::<DayTime>().advance = false;
        for _ in 0..8 {
            app.update();
        }
        assert_eq!(app.world().resource::<DayTime>().ticks, ticks);
        app.world_mut().trigger(SaveWorld { wait: true });
        ticks
    };
    let mut app = folder.app();
    app.update();
    assert_eq!(
        *app.world().resource::<DayTime>(),
        DayTime {
            ticks: saved,
            advance: true
        }
    );
}

/// One pickaxe-like `item` worn by `damage` uses.
fn worn(item: voxel_inventory::Item, damage: u16) -> ItemStack {
    ItemStack {
        components: ItemComponents { damage },
        ..ItemStack::new(item, 1)
    }
}

/// Number of chunk entities in the app.
fn chunk_entities(app: &mut App) -> usize {
    let world = app.world_mut();
    world.query::<&ChunkCoord>().iter(world).count()
}

/// Leaving for the title screen saves the world and takes every chunk away; entering it
/// again seeds the terrain from the world and brings the edit back from disk.
#[test]
fn a_world_can_be_left_and_entered_again() {
    let folder = Folder::new("return");
    let cell = IVec3::new(3, 40, 5);
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    let mut app = folder.app();
    load(&mut app, origin);
    let glass = glass(&app);
    set(&mut app, cell, glass);
    // As the settings screen's leave button does.
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    app.update();
    for _ in 0..5 {
        app.update();
    }
    assert!(app.world().resource::<ChunkMap>().0.is_empty());
    assert!(app.world().resource::<EditedChunks>().0.is_empty());
    assert_eq!(chunk_entities(&mut app), 0);
    assert!(app.world().get_resource::<WorldSave>().is_none());

    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let pack = app.world().resource::<Generator>().clone();
    WorldSave::open(folder.0.clone(), registry)
        .expect("world opens")
        .enter(&mut app.world_mut().commands(), &pack)
        .expect("world enters");
    app.world_mut().flush();
    app.update();
    assert_eq!(app.world().resource::<Generator>().0.config().seed, 7);
    let entity = load(&mut app, origin);
    assert_eq!(get(&mut app, cell), Some(glass));
    assert!(app.world().get::<Unsaved>(entity).is_none());
    assert_eq!(
        chunk_entities(&mut app),
        app.world().resource::<ChunkMap>().0.len()
    );
}

/// Bad animal data must fail in the isolated world before changing its last readable bytes.
#[test]
fn animal_records_validate_identity_capacity_and_diets_before_writing() {
    use serde_json::{Value, json};
    let folder = Folder::new("animal-validation");
    drop(folder.app());
    let path = folder.0.join("entities.json");
    let mut file: Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["animals"], json!([]));
    let record = json!({
        "home": [-2,-2], "slot": 1, "kind":"reedheron",
        "position":[-4.0,64.0,7.5], "yaw":0.25, "last_safe":[-4.0,64.0,7.5],
        "roam_center":[-4.0,64.0,7.5], "retained":true,"feed_cooldown":149
    });
    let open = || {
        WorldSave::open(folder.0.clone(), Arc::clone(&common::rules().blocks.0))
    };
    for (key, value) in [
        ("home", json!([-2, 1])),
        ("home", json!([i32::MIN, 0])),
        ("slot", json!(2)),
        ("kind", json!("other")),
        ("feed_cooldown", json!(151)),
        ("last_safe", json!([0, -130, 0])),
        ("roam_center", json!([0, 4000, 0])),
        ("position", json!([1e60, 0, 0])),
        ("extra", json!(1)),
    ] {
        let mut bad = record.clone();
        bad[key] = value;
        file["animals"] = json!([bad]);
        let bytes = serde_json::to_vec(&file).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(open().is_err(), "accepted invalid {key}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    // An array in field order must not bypass the named-record contract.
    file["animals"] = json!([[
        [-2, -2],
        1,
        "reedheron",
        [-4., 64., 7.5],
        0.25,
        [-4., 64., 7.5],
        [-4., 64., 7.5],
        true,
        149
    ]]);
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    assert!(matches!(open(), Err(voxel_world::SaveError::Json(_))));
    for count in [2, 5] {
        file["animals"] = Value::Array(
            (0..count)
                .map(|n| {
                    let mut r = record.clone();
                    if count == 5 {
                        r["home"] = json!([2 * n, 0]);
                    }
                    r
                })
                .collect(),
        );
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(open().is_err(), "accepted {count} overlapping records");
    }
    file["animals"] = json!([record]);
    let bytes = serde_json::to_vec(&file).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let save = open().unwrap();
    save.check_animal_foods(&common::rules().animal_foods)
        .unwrap();
    assert!(
        save.check_animal_foods(&voxel_assets::AnimalFoods::default())
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    drop(save);
    let mut app = folder.app();
    app.update();
    assert_eq!(
        app.world()
            .resource::<voxel_world::Animals>()
            .dormant_count(),
        1
    );
    app.world_mut().trigger(SaveWorld { wait: true });
    let restored: Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(restored["animals"], file["animals"]);
}

/// A raw checkpoint must not replace a readable generation with an invalid wildlife record.
#[test]
fn invalid_wildlife_publication_leaves_the_previous_manifest_readable() {
    let folder = Folder::new("animal-publication");
    let blocks = &common::rules().blocks.0;
    let level = Level::builder().name("checkpoint".into()).seed(7).build();
    let mut save =
        WorldSave::create(folder.0.clone(), &level, Arc::clone(blocks))
            .unwrap();
    let path = folder.0.join("checkpoint.json");
    let mut file: serde_json::Value =
        save.read_json("entities.json").unwrap().unwrap();
    save.commit_checkpoint(
        &level,
        &serde_json::to_vec(&file).unwrap(),
        &default(),
    )
    .unwrap();
    let original = std::fs::read(&path).unwrap();
    file["animals"] = serde_json::json!([{
        "home": [1, 0], "slot": 0, "kind": "sailbuck", "position": [0.,3583.,0.],
        "yaw": 0., "last_safe": [0.,0.,0.], "roam_center":[0.,0.,0.],
        "retained": true, "feed_cooldown": 0
    }]);
    save.commit_checkpoint(
        &level,
        &serde_json::to_vec(&file).unwrap(),
        &default(),
    )
    .expect_err("the whole body must fit under the ceiling");
    // The async API must reject the same payload before handing off any chunk writes.
    save.queue_checkpoint(serde_json::to_vec(&file).unwrap(), default())
        .expect_err("invalid raw population cannot reach the worker");
    assert_eq!(std::fs::read(path).unwrap(), original);
    drop(save);
    WorldSave::open(folder.0.clone(), Arc::clone(blocks)).unwrap();
}
