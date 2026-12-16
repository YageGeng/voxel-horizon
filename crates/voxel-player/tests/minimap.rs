//! Public projection, work scheduling, history and frame costs on an installed client mirror.

use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use bevy::{
    ecs::system::RunSystemOnce,
    prelude::*,
    state::app::StatesPlugin,
    tasks::{AsyncComputeTaskPool, TaskPoolBuilder},
    time::TimeUpdateStrategy,
};
use voxel_assets::{Blocks, ContentRules};
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile, CellEdit, Chunk, ChunkPos, LocalPos};
use voxel_player::{
    CameraMode, ExploredMap, InventoryMenu, LocalPlayer, Look, MapPixel,
    MapProjection, MapSurface as Surface, MinimapHud,
};
use voxel_world::{ChunkData, ChunkMap, ChunkRevision, RemoteChunks};

/// One player, installed columns and a real background projector. There is no terrain generator.
struct Mirror {
    app: App,
    player: Entity,
}

impl Mirror {
    /// Give this test binary one worker so a queued barrier can hold outstanding snapshots.
    fn new() -> Self {
        AsyncComputeTaskPool::get_or_init(|| {
            TaskPoolBuilder::new().num_threads(1).build()
        });
        let blocks = ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .expect("shipped map materials")
        .blocks;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ChunkMap>()
            .init_resource::<ExploredMap>()
            .insert_resource(blocks)
            .add_systems(Update, |mut projection: MapProjection<'_, '_>| {
                projection.advance(|_| Some(0))
            });
        let player = app
            .world_mut()
            .spawn((LocalPlayer, Transform::default()))
            .id();
        let mut mirror = Self { app, player };
        mirror.install(IVec2::ZERO, true);
        mirror
    }

    /// Install every layer and the biome tile with an optional water surface at Y = -1.
    fn install(&mut self, key: IVec2, water: bool) {
        let world = self.app.world_mut();
        let blocks = &world.resource::<Blocks>().0;
        let pool = blocks
            .default_state(blocks.block_by_name("water").expect("water block"));
        let air = Arc::new(Chunk::Uniform(BlockId::AIR));
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let chunk = if water && y == -1 {
                Arc::new(Chunk::Uniform(pool))
            } else {
                Arc::clone(&air)
            };
            RemoteChunks(world).install_snapshot(
                ChunkPos(IVec3::new(key.x, y, key.y)),
                ChunkRevision(0),
                chunk,
            );
        }
        world.resource_mut::<ChunkMap>().0.set_biomes(
            key,
            Arc::new(BiomeTile {
                cells: [Biome::RiverValley; BiomeTile::CELLS],
            }),
        );
        world.resource_mut::<ExploredMap>().install(key, 0);
    }

    /// Edit the installed layer itself so outstanding jobs keep their old Arc snapshots.
    fn layer(&mut self, pos: ChunkPos) -> Mut<'_, ChunkData> {
        let world = self.app.world_mut();
        let entity = *world
            .resource::<ChunkMap>()
            .0
            .get(&pos)
            .expect("installed column");
        world.get_mut::<ChunkData>(entity).expect("installed layer")
    }

    /// Wait for publication, without assuming a particular completion frame.
    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.app.update();
            let stats = self.app.world().resource::<ExploredMap>().stats();
            assert!(
                stats.running <= 4
                    && stats.queued + stats.running <= stats.tiles
            );
            if stats.running + stats.queued == 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "projection timed out: {stats:?}"
            );
            std::thread::yield_now();
        }
    }

    /// Request a fresh baseline after replacing any subset of the central column.
    fn rescan(&mut self) -> MapPixel {
        self.app
            .world_mut()
            .resource_mut::<ExploredMap>()
            .install(IVec2::ZERO, 0);
        self.settle();
        let map = self.app.world().resource::<ExploredMap>();
        let (pixel, live) = map
            .row(IVec2::ZERO, 1)
            .next()
            .flatten()
            .expect("projected origin");
        assert!(live);
        pixel
    }

    /// Collect all 256 known samples from the central tile, rejecting holes or stale results.
    fn pixels(&self) -> Vec<MapPixel> {
        let map = self.app.world().resource::<ExploredMap>();
        (0..16)
            .flat_map(|z| map.row(IVec2::Y * z, 16))
            .map(|item| {
                let (pixel, live) = item.expect("complete tile");
                assert!(live);
                pixel
            })
            .collect()
    }

    /// Hold the worker until the returned sender is dropped, including on panic.
    fn pause(&self) -> mpsc::Sender<()> {
        let (release, wait) = mpsc::channel();
        let (entered, ready) = mpsc::channel();
        AsyncComputeTaskPool::get()
            .spawn(async move {
                entered.send(()).expect("barrier receiver");
                let _ = wait.recv_timeout(Duration::from_secs(5));
            })
            .detach();
        ready
            .recv_timeout(Duration::from_secs(5))
            .expect("worker barrier");
        release
    }
}

/// The topmost visible host wins. Narrow engineered bridges have priority only over water.
#[test]
fn exposed_materials_narrow_decks_and_clearings() {
    let mut mirror = Mirror::new();
    let blocks = Arc::clone(&mirror.app.world().resource::<Blocks>().0);
    let id = |name| blocks.default_state(blocks.block_by_name(name).unwrap());
    let cell = |x, y, z| LocalPos::new(x, y, z).unwrap();
    assert_eq!(
        mirror.rescan(),
        MapPixel {
            height: -1,
            surface: Surface::Water,
            biome: Biome::RiverValley
        }
    );
    for (name, expected) in [
        ("oak_planks", Surface::Wood),
        ("cobblestone", Surface::Stone),
        ("stone_slab", Surface::Stone),
        ("oak_leaves", Surface::Water),
        ("glass", Surface::Water),
        ("torch", Surface::Water),
    ] {
        Arc::make_mut(&mut mirror.layer(ChunkPos::default()).0)
            .set(cell(0, 0, 0), id(name));
        assert_eq!(mirror.rescan().surface, expected, "{name}");
    }
    for (name, expected) in [
        ("grass", Surface::Grass),
        ("oak_leaves", Surface::Leaves),
        ("glass", Surface::Ice),
        ("oak_log", Surface::Wood),
        ("chest", Surface::Wood),
        ("iron_ore", Surface::Stone),
        ("stone", Surface::Stone),
        ("sand", Surface::Sand),
        ("snow", Surface::Snow),
        ("dirt", Surface::Earth),
    ] {
        let mut layer = mirror.layer(ChunkPos::default());
        let bed = Arc::make_mut(&mut layer.0);
        for x in 0..2 {
            for z in 0..2 {
                bed.set(cell(x, 1, z), id(name));
                bed.set(cell(x, 2, z), id("tall_grass"));
                bed.set(cell(x, 3, z), id("torch"));
            }
        }
        let pixel = mirror.rescan();
        assert_eq!((pixel.surface, pixel.height), (expected, 1), "{name}");
    }
    // The canopy covers the roof, which covers the ground. Reveal one host at a time.
    for (y, state, expected) in [
        (4, id("glass"), Surface::Ice),
        (9, id("oak_leaves"), Surface::Leaves),
        (9, BlockId::AIR, Surface::Ice),
        (4, BlockId::AIR, Surface::Earth),
        (1, BlockId::AIR, Surface::Water),
    ] {
        for x in 0..2 {
            for z in 0..2 {
                Arc::make_mut(&mut mirror.layer(ChunkPos::default()).0)
                    .set(cell(x, y, z), state);
            }
        }
        assert_eq!(mirror.rescan().surface, expected);
    }
    for y in [-1, 0] {
        mirror.layer(ChunkPos(IVec3::Y * y)).0 =
            Arc::new(Chunk::Uniform(BlockId::AIR));
    }
    assert_eq!(mirror.rescan().surface, Surface::Empty);
}

/// Arbitrary repeated edits, under-surface mining and cover writes match complete reprojection.
#[test]
fn incremental_and_complete_projection_match() {
    let mut mirror = Mirror::new();
    mirror.settle();
    let blocks = &mirror.app.world().resource::<Blocks>().0;
    let states = [
        "dirt",
        "glass",
        "oak_planks",
        "stone_slab",
        "sand",
        "oak_leaves",
    ]
    .map(|name| blocks.default_state(blocks.block_by_name(name).unwrap()));
    let mut seed = 1234567_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 8
    };
    for _ in 0..40 {
        let before = mirror.pixels();
        let mut touched = [false; 256];
        for _ in 0..10 {
            let index = next() as usize % Chunk::VOLUME;
            let local = LocalPos::from_index(index).unwrap();
            let cell = local.as_ivec3();
            touched
                [((cell.x / 2) + (cell.z / 2) * 16).cast_unsigned() as usize] =
                true;
            let pos = ChunkPos(IVec3::NEG_Y * (next() % 3) as i32);
            let state = states[next() as usize % states.len()];
            Arc::make_mut(&mut mirror.layer(pos).0).set(local, state);
            let writes = [
                (index as u16, CellEdit::Set(state)),
                (index as u16, CellEdit::SetOverlay(state)),
                (index as u16, CellEdit::RemoveOverlay),
            ];
            mirror.app.world_mut().resource_mut::<ExploredMap>().edit(
                IVec2::ZERO,
                0,
                &writes,
            );
        }
        mirror.settle();
        let after = mirror.pixels();
        for (index, dirty) in touched.into_iter().enumerate() {
            if !dirty {
                assert_eq!(after[index], before[index]);
            }
        }
        mirror.rescan();
        assert_eq!(after, mirror.pixels());
    }
}

/// Multiple writes to one footprint must not publish a neighboring edit before its notification.
#[test]
fn repeated_edits_only_publish_the_notified_footprint() {
    let mut mirror = Mirror::new();
    mirror.settle();
    let deck = mirror
        .app
        .world()
        .resource::<Blocks>()
        .0
        .state_by_name("oak_planks")
        .unwrap();
    // Stage two adjacent changes, but release only the first footprint to the projector.
    let mut layer = mirror.layer(ChunkPos::default());
    for x in [0, 2] {
        Arc::make_mut(&mut layer.0).set(LocalPos::new(x, 0, 0).unwrap(), deck);
    }
    let writes = [
        (0, CellEdit::Set(deck)),
        (0, CellEdit::SetOverlay(deck)),
        (0, CellEdit::RemoveOverlay),
    ];
    mirror.app.world_mut().resource_mut::<ExploredMap>().edit(
        IVec2::ZERO,
        0,
        &writes,
    );
    mirror.settle();
    let pixels = mirror.pixels();
    assert_eq!(pixels[0].surface, Surface::Wood);
    assert!(
        pixels[1..]
            .iter()
            .all(|pixel| pixel.surface == Surface::Water)
    );
    mirror.app.world_mut().resource_mut::<ExploredMap>().edit(
        IVec2::ZERO,
        0,
        &[(2, CellEdit::Set(deck))],
    );
    mirror.settle();
    assert_eq!(mirror.pixels()[1].surface, Surface::Wood);
}

/// Probe all four quadrants of a seam, including the last footprint of negative chunks.
#[test]
fn negative_boundaries_do_not_transpose_wrap_or_extrapolate() {
    let mut mirror = Mirror::new();
    let grass = mirror
        .app
        .world()
        .resource::<Blocks>()
        .0
        .state_by_name("grass")
        .unwrap();
    for z in -2..=1 {
        for x in -2..=1 {
            mirror.install(IVec2::new(x, z), false);
        }
    }
    // The initial pool is not a part of this height-coded fixture.
    mirror.layer(ChunkPos(IVec3::NEG_Y)).0 =
        Arc::new(Chunk::Uniform(BlockId::AIR));
    let mut expected = Vec::new();
    for z in [-33_i32, -32, -1, 0, 31, 32] {
        for x in [-33_i32, -32, -1, 0, 31, 32] {
            let pixel = IVec2::new(x.div_euclid(2), z.div_euclid(2));
            // Keep the lowest encoded seam sample above the world floor (-128).
            let h = 3 * x + z + 8;
            for dz in 0..2 {
                for dx in 0..2 {
                    let (pos, local) = ChunkPos::from_world(IVec3::new(
                        2 * pixel.x + dx,
                        h,
                        2 * pixel.y + dz,
                    ));
                    Arc::make_mut(&mut mirror.layer(pos).0).set(local, grass);
                }
            }
            expected.push((pixel, h as i16));
        }
    }
    mirror.settle();
    let map = mirror.app.world().resource::<ExploredMap>();
    for (pixel, height) in expected {
        assert_eq!(
            map.row(pixel, 1).next().flatten().unwrap().0.height,
            height
        );
    }
    for edge in [i32::MIN / 2 - 1, i32::MAX / 2 + 1] {
        assert!(map.row(IVec2::splat(edge), 1).next().flatten().is_none());
    }
}

/// Exercise a long walk and a discontinuous jump, including churn in both bounded tables.
#[test]
fn ten_thousand_columns_keep_only_bounded_history_and_work() {
    let mut mirror = Mirror::new();
    mirror.settle();
    let player = mirror.player;
    let world = mirror.app.world_mut();
    // Reuse the immutable layers of a flat sea for sequential mirror installs.
    let layers: Vec<_> = (ChunkPos::MIN_Y..ChunkPos::MAX_Y)
        .map(|y| (y, world.resource::<ChunkMap>().0[&ChunkPos(IVec3::Y * y)]))
        .collect();
    let biomes =
        Arc::clone(world.resource::<ChunkMap>().0.biomes(IVec2::ZERO).unwrap());
    let mut peak = 0;
    let deadline = Instant::now() + Duration::from_secs(60);
    for x in 1..10_000 {
        let key = IVec2::new(x, -x);
        let mut chunks = world.resource_mut::<ChunkMap>();
        for &(y, entity) in &layers {
            chunks.0.insert(ChunkPos(IVec3::new(x, y, -x)), entity);
        }
        chunks.0.set_biomes(key, Arc::clone(&biomes));
        world.get_mut::<Transform>(player).unwrap().translation =
            IVec3::new(x, 0, -x).as_vec3() * Chunk::SIZE as f32;
        world.resource_mut::<ExploredMap>().install(key, 0);
        loop {
            world.run_schedule(Update);
            let map = world.resource::<ExploredMap>();
            let stats = map.stats();
            peak = peak.max(stats.cache_bytes);
            assert!(stats.tiles <= ExploredMap::CAPACITY);
            assert!(stats.queued + stats.running <= stats.tiles);
            if map.row(key * 16, 1).next().flatten().is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "stalled at {x}");
            std::thread::yield_now();
        }
        if x >= 8 {
            let old = key - IVec2::new(8, -8);
            world.resource_mut::<ExploredMap>().retire(old);
            let mut chunks = world.resource_mut::<ChunkMap>();
            for &(y, _) in &layers {
                chunks.0.remove(&ChunkPos(IVec3::new(old.x, y, old.y)));
            }
        }
    }
    let map = world.resource::<ExploredMap>();
    assert!(map.row(IVec2::ZERO, 1).next().flatten().is_none());
    assert_eq!(map.stats().tiles, ExploredMap::CAPACITY);
    assert!(
        !map.row(IVec2::new(9990, -9990) * 16, 1)
            .next()
            .flatten()
            .unwrap()
            .1
    );
    // Fill all pending slots, then move far enough to invalidate the previous viewport.
    let mut map = world.resource_mut::<ExploredMap>();
    // The eight live tiles are protected from distant overflow. Give them fresh baselines too.
    for i in 9992..10_000 {
        map.install(IVec2::new(i, -i), 1);
    }
    for i in 0..4096 {
        map.install(IVec2::new(-i, i), 0);
        peak = peak.max(map.stats().cache_bytes);
    }
    let center = IVec2::new(i32::MIN / Chunk::SIZE, i32::MAX / Chunk::SIZE);
    world.get_mut::<Transform>(player).unwrap().translation =
        Vec3::new(i32::MIN as f32, 0., i32::MAX as f32);
    world.run_schedule(Update);
    let mut map = world.resource_mut::<ExploredMap>();
    // The two stale queued keys polled on recentering have no mirror layers.
    for i in 0..4 {
        map.install(center + IVec2::X * i, 12345);
    }
    assert_eq!(map.stats().queued, ExploredMap::CAPACITY);
    let contacted = world
        .run_system_once(move |mut projection: MapProjection<'_, '_>| {
            let requested = std::cell::Cell::new(false);
            projection.advance(|key| {
                requested.set(requested.get() || key == center);
                Some(12345)
            });
            requested.get()
        })
        .unwrap();
    assert!(contacted, "new center must receive a dispatch slot");
    let pixels = ExploredMap::CAPACITY * size_of::<[MapPixel; 256]>();
    eprintln!(
        "map pixel cap={pixels} bytes, peak estimated cache={peak} bytes"
    );
    assert_eq!(pixels, 2 * 1024 * 1024);
    assert!(peak < 4 * 1024 * 1024);
    let mut map = world.resource_mut::<ExploredMap>();
    map.clear();
    let stats = map.stats();
    assert_eq!((stats.tiles, stats.queued, stats.running), (0, 0, 0));
}

/// Continuous local edits must leave a turn for new terrain even with one free worker.
#[test]
fn one_free_worker_alternates_edits_and_new_tiles() {
    let mut mirror = Mirror::new();
    mirror.settle();
    for x in 2..=4 {
        mirror.install(IVec2::X * x, true);
    }
    let _barrier = mirror.pause();
    mirror.app.update();
    assert_eq!(
        mirror.app.world().resource::<ExploredMap>().stats().running,
        2
    );
    mirror.app.update();
    assert_eq!(
        mirror.app.world().resource::<ExploredMap>().stats().running,
        3
    );
    mirror.install(IVec2::X, true);
    let world = mirror.app.world_mut();
    let dispatch = |world: &mut World| {
        world.resource_mut::<ExploredMap>().edit(
            IVec2::ZERO,
            0,
            &[(0, CellEdit::RemoveOverlay)],
        );
        // Only a real dispatch consults the subscription while the other three jobs are held.
        let chosen = world
            .run_system_once(|mut projection: MapProjection<'_, '_>| {
                let requests = std::cell::RefCell::new(Vec::new());
                projection.advance(|key| {
                    requests.borrow_mut().push(key);
                    Some(0)
                });
                requests.into_inner()
            })
            .unwrap();
        let stats = world.resource::<ExploredMap>().stats();
        assert_eq!((stats.queued, stats.running), (1, 4));
        chosen
    };
    assert_eq!(dispatch(world), [IVec2::ZERO]);
    // Replace the live baseline in place to cancel just the job in the fourth slot.
    world.resource_mut::<ExploredMap>().install(IVec2::ZERO, 0);
    assert_eq!(dispatch(world), [IVec2::X]);
}

/// Never dispatch or publish on the strength of a cache ticket after its authority disappeared.
#[test]
fn stale_subscription_cannot_start_or_publish_work() {
    let mut mirror = Mirror::new();
    mirror.app.update();
    // The worker reaches the barrier after the snapshot, before the next collection.
    let _barrier = mirror.pause();
    let world = mirror.app.world_mut();
    let key = IVec2::ZERO;
    world
        .run_system_once(|mut projection: MapProjection<'_, '_>| {
            projection.advance(|_| None);
        })
        .unwrap();
    let map = world.resource::<ExploredMap>();
    assert_eq!(map.stats().tiles, 0);
    assert!(map.row(key, 1).next().flatten().is_none());
    world.resource_mut::<ExploredMap>().install(key, 1);
    // The mirror still advertises a different sequence, so the queued job is stale too.
    mirror.app.update();
    let stats = mirror.app.world().resource::<ExploredMap>().stats();
    assert_eq!((stats.tiles, stats.queued, stats.running), (0, 0, 0));
}

/// Trim uniform sky without skipping validation of any installed layer or shifting heights.
#[test]
fn captures_trim_empty_sky_without_shifting_heights() {
    let mut mirror = Mirror::new();
    let top = ChunkPos(IVec3::Y * (ChunkPos::MAX_Y - 1));
    // Unique layer allocations make retained worker references directly observable.
    let layers = (ChunkPos::MIN_Y..ChunkPos::MAX_Y)
        .map(|y| {
            let mut layer = mirror.layer(ChunkPos(IVec3::Y * y));
            layer.0 = Arc::new((*layer.0).clone());
            (y, Arc::clone(&layer.0))
        })
        .collect::<Vec<_>>();
    let barrier = mirror.pause();
    mirror.app.update();
    for (y, chunk) in layers {
        assert_eq!(
            Arc::strong_count(&chunk),
            if y < 0 { 3 } else { 2 },
            "layer {y}"
        );
    }
    drop(barrier);
    mirror.settle();
    assert_eq!(mirror.pixels()[0].height, -1);
    let world = mirror.app.world_mut();
    let entity = world.resource::<ChunkMap>().0[&top];
    world.entity_mut(entity).remove::<ChunkData>();
    world.resource_mut::<ExploredMap>().install(IVec2::ZERO, 0);
    mirror.app.update();
    let map = mirror.app.world().resource::<ExploredMap>();
    assert_eq!(map.stats().running, 0);
    assert!(!map.row(IVec2::ZERO, 1).next().flatten().unwrap().1);
}

/// An edit arriving twice inside consecutive jobs must be rescued; old work cannot outlive a close.
#[test]
fn overlapping_revisions_publish_other_pixels_and_rescue_the_hot_one() {
    let mut mirror = Mirror::new();
    let key = IVec2::ZERO;
    let blocks = &mirror.app.world().resource::<Blocks>().0;
    let deck =
        blocks.default_state(blocks.block_by_name("oak_planks").unwrap());
    mirror.app.update();
    for revision in 0..2 {
        let edits = [(
            0,
            CellEdit::Set(if revision == 0 { deck } else { BlockId::AIR }),
        )];
        let world = mirror.app.world_mut();
        assert!(RemoteChunks(world).apply_delta(
            ChunkPos::default(),
            ChunkRevision(revision),
            ChunkRevision(revision + 1),
            &edits
        ));
        world.resource_mut::<ExploredMap>().edit(key, 0, &edits);
        let barrier = mirror.pause();
        mirror.app.update();
        drop(barrier);
        let map = mirror.app.world().resource::<ExploredMap>();
        assert_eq!(
            map.row(IVec2::ONE, 1).next().flatten().unwrap().0.surface,
            Surface::Water
        );
        if revision == 0 {
            assert!(map.row(key, 1).next().flatten().is_none());
        }
    }
    // A contended runner may exhaust the 100 µs safety budget before the rescan.
    mirror.settle();
    assert_eq!(mirror.pixels()[0].surface, Surface::Water);
    let world = mirror.app.world_mut();
    world.resource_mut::<ExploredMap>().install(key, 1);
    world
        .run_system_once(|mut projection: MapProjection<'_, '_>| {
            projection.advance(|_| Some(1));
        })
        .unwrap();
    let mut map = world.resource_mut::<ExploredMap>();
    assert_eq!(map.stats().running, 1);
    map.retire(key);
    assert_eq!(map.stats().running, 0);
    assert!(!map.row(key, 1).next().flatten().unwrap().1);
    map.clear();
    assert!(map.row(key, 1).next().flatten().is_none());
}

/// Install the HUD with a real image asset store, while leaving the window backend absent.
fn hud() -> App {
    let Mirror { mut app, player } = Mirror::new();
    app.add_plugins((AssetPlugin::default(), StatesPlugin, MinimapHud))
        .init_asset::<Image>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(17),
        ))
        .init_resource::<CameraMode>()
        .init_resource::<InventoryMenu>()
        .insert_resource(voxel_world::RemoteWorld)
        .insert_state(voxel_core::GameState::InGame);
    app.world_mut().entity_mut(player).insert(Look::default());
    app.finish();
    app.cleanup();
    let mut mirror = Mirror { app, player };
    mirror.settle();
    // Wait out the 15 Hz redraw throttle and confirm that the map texture contains water.
    for _ in 0..6 {
        mirror.app.update();
    }
    let world = mirror.app.world_mut();
    let image = world
        .query::<(&Name, &ImageNode)>()
        .iter(world)
        .find(|(name, _)| name.as_str() == "Explored surface")
        .expect("map node")
        .1;
    let bytes = world
        .resource::<Assets<Image>>()
        .get(&image.image)
        .expect("map image")
        .data
        .as_ref()
        .expect("CPU map pixels");
    assert!(bytes.as_chunks::<4>().0.contains(&[0x48, 0x7f, 0x9b, 0xff]));
    mirror.app
}

/// Heading is independent of pitch and the map image, even across vertical camera directions.
#[test]
fn turning_three_hundred_frames_never_uploads_terrain() {
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut app = hud();
    let world = app.world_mut();
    let marker = world
        .query::<(Entity, &Name)>()
        .iter(world)
        .find(|(_, name)| name.as_str() == "Player heading")
        .unwrap()
        .0;
    let mut cursor = world
        .resource::<Messages<AssetEvent<Image>>>()
        .get_cursor_current();
    for frame in 0..300 {
        let (yaw, direction) = [
            (0., Vec2::NEG_Y),
            (-FRAC_PI_2, Vec2::X),
            (PI, Vec2::Y),
            (FRAC_PI_2, Vec2::NEG_X),
        ][frame % 4];
        let world = app.world_mut();
        *world.query::<&mut Look>().single_mut(world).unwrap() = Look {
            yaw,
            pitch: if frame % 2 == 0 {
                FRAC_PI_2
            } else {
                -FRAC_PI_2
            },
        };
        app.update();
        let world = app.world();
        let heading =
            world.get::<UiTransform>(marker).unwrap().rotation * Vec2::NEG_Y;
        assert!((heading - direction).length() < 0.0001);
        assert!(
            !cursor
                .read(world.resource::<Messages<AssetEvent<Image>>>())
                .any(|event| matches!(event, AssetEvent::Modified { .. }))
        );
    }
}

/// Measure whole headless frames, including the real projection, UI update and asset notifications.
#[test]
#[ignore = "release minimap frame measurement"]
fn minimap_frame_cost() {
    let mut app = hud();
    let world = app.world_mut();
    let player = world
        .query_filtered::<Entity, With<LocalPlayer>>()
        .single(world)
        .unwrap();
    // Fill the entire viewport and the two shading borders from actual installed columns.
    let mut mirror = Mirror { app, player };
    let blocks = Arc::clone(&mirror.app.world().resource::<Blocks>().0);
    let states = ["grass", "stone", "water", "oak_leaves"]
        .map(|name| blocks.default_state(blocks.block_by_name(name).unwrap()));
    let varied = Arc::new(Chunk::from_fn(|pos| {
        let cell = pos.as_ivec3();
        let i = ((cell.x / 2) + (cell.z / 2) * 16).cast_unsigned() as usize;
        if cell.y == (i % 11) as i32 {
            states[i % 4]
        } else {
            BlockId::AIR
        }
    }));
    for z in -4..=4 {
        for x in -4..=4 {
            let key = IVec2::new(x, z);
            if key != IVec2::ZERO {
                mirror.install(key, false);
                mirror.layer(ChunkPos(IVec3::new(x, 0, z))).0 =
                    Arc::clone(&varied);
            }
        }
    }
    mirror.settle();
    let mut app = mirror.app;
    let mut map = app.world_mut().resource_mut::<ExploredMap>();
    for z in -4..=4 {
        map.retire(IVec2::new(-4, z));
    }
    // Consume any asset changes caused by the fixture before opening the baseline cursor.
    for _ in 0..6 {
        app.update();
    }
    let deck =
        blocks.default_state(blocks.block_by_name("oak_planks").unwrap());
    let mut rev = 0;
    let mut latency = Vec::new();
    for stage in ["baseline", "turn", "walk", "edit"] {
        // Removing only the anchor skips projection and paint on the identical app schedule.
        if stage == "baseline" {
            app.world_mut().entity_mut(player).remove::<LocalPlayer>();
        } else if stage == "turn" {
            app.world_mut().entity_mut(player).insert(LocalPlayer);
        }
        let mut samples = Vec::new();
        let mut uploads = 0;
        let mut cursor = app
            .world()
            .resource::<Messages<AssetEvent<Image>>>()
            .get_cursor_current();
        let mut pending = None;
        for frame in 0..1260 {
            let world = app.world_mut();
            world.get_mut::<Look>(player).unwrap().yaw += 0.01;
            if stage == "walk" {
                world.get_mut::<Transform>(player).unwrap().translation.x =
                    (frame % 160) as f32 * 0.125;
            }
            let mut notified = None;
            if stage == "edit" && frame % 12 == 0 && pending.is_none() {
                let state = if rev % 2 == 0 { deck } else { BlockId::AIR };
                let edit = [(0, CellEdit::Set(state))];
                assert!(RemoteChunks(world).apply_delta(
                    ChunkPos::default(),
                    ChunkRevision(rev),
                    ChunkRevision(rev + 1),
                    &edit
                ));
                notified = Some(edit);
                rev += 1;
                pending = Some(frame);
            }
            let start = Instant::now();
            if let Some(edit) = notified {
                world
                    .resource_mut::<ExploredMap>()
                    .edit(IVec2::ZERO, 0, &edit);
            }
            app.update();
            if frame >= 60 {
                samples.push(start.elapsed());
            }
            let changed = cursor
                .read(app.world().resource::<Messages<AssetEvent<Image>>>())
                .any(|event| matches!(event, AssetEvent::Modified { .. }));
            if changed {
                uploads += 1;
                if let Some(sent) = pending.take() {
                    latency.push((frame - sent) * 17);
                }
            }
            // Yield CPU time to the real worker pool without adding waits to any measured frame.
            std::thread::yield_now();
        }
        samples.sort_unstable();
        eprintln!(
            "map {stage}: samples={} p50={:?} p95={:?} p99={:?} uploads={uploads}",
            samples.len(),
            samples[599],
            samples[1139],
            samples[1187]
        );
        if matches!(stage, "baseline" | "turn") {
            assert_eq!(uploads, 0);
        }
    }
    latency.sort_unstable();
    assert!(!latency.is_empty());
    eprintln!(
        "map edits: n={} 17-ms simulation commit to image p95={}ms",
        latency.len(),
        latency[latency.len() * 95 / 100]
    );
}

/// Even an entire continuously changing water row must eventually leave the unknown state.
#[test]
fn continuous_conflicts_share_the_rescan_budget() {
    let mut mirror = Mirror::new();
    let key = IVec2::ZERO;
    let edits: Vec<_> =
        (0..16).map(|i| (i * 2, CellEdit::RemoveOverlay)).collect();
    mirror.app.update();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut previous = 0;
    for revision in 0..64 {
        let world = mirror.app.world_mut();
        assert!(RemoteChunks(world).apply_delta(
            ChunkPos::default(),
            ChunkRevision(revision),
            ChunkRevision(revision + 1),
            &edits
        ));
        world.resource_mut::<ExploredMap>().edit(key, 0, &edits);
        // Finish this job while keeping the next one queued behind the worker barrier.
        let barrier = mirror.pause();
        mirror.app.update();
        drop(barrier);
        assert!(Instant::now() < deadline);
        let count = mirror
            .app
            .world()
            .resource::<ExploredMap>()
            .row(key, 16)
            .flatten()
            .count();
        assert!(count >= previous && count <= previous + 2);
        if count == 16 {
            return;
        }
        previous = count;
    }
    assert_eq!(previous, 16, "a hot prefix starved later water pixels");
}
