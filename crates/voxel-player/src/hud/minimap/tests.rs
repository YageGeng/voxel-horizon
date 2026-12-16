//! The renderer-independent surface, lifetime, memory and scheduling contracts.

use super::*;
use bevy::ecs::system::RunSystemOnce;
use surface::{AREA, Stack, Surface};
use voxel_assets::ContentRules;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Biome, BiomeTile, Chunk, LocalPos, SkyScan};
use voxel_world::{ChunkRevision, RemoteChunks};

/// Load the same tags and collision data used in normal play.
fn rules() -> ContentRules {
    ContentRules::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content"),
    )
    .unwrap()
}

/// An elevated test bed with one uniform water layer, above empty layers and below clear sky.
fn pool(blocks: &BlockRegistry) -> Stack {
    let water = blocks.default_state(blocks.block_by_name("water").unwrap());
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    let mut layers = vec![air; SkyScan::LAYERS];
    layers[(-ChunkPos::MIN_Y - 1) as usize] = Arc::new(Chunk::Uniform(water));
    Stack {
        layers,
        biomes: Arc::new(BiomeTile {
            cells: [Biome::RiverValley; BiomeTile::CELLS],
        }),
        materials: Arc::new(Materials::from(blocks)),
    }
}

/// The topmost visible host wins. Narrow engineered bridges have priority only over water.
#[test]
fn exposed_materials_narrow_decks_and_clearings() {
    let blocks = rules().blocks;
    let mut stack = pool(&blocks.0);
    let layer = (-ChunkPos::MIN_Y) as usize;
    let id = |name| {
        blocks
            .0
            .default_state(blocks.0.block_by_name(name).unwrap())
    };
    let cell = |x, y, z| LocalPos::new(x, y, z).unwrap();
    assert_eq!(
        stack.pixel(0),
        Pixel {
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
        Arc::make_mut(&mut stack.layers[layer]).set(cell(0, 0, 0), id(name));
        assert_eq!(stack.pixel(0).surface, expected, "{name}");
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
        let bed = Arc::make_mut(&mut stack.layers[layer]);
        for x in 0..2 {
            for z in 0..2 {
                bed.set(cell(x, 1, z), id(name));
                bed.set(cell(x, 2, z), id("tall_grass"));
                bed.set(cell(x, 3, z), id("torch"));
            }
        }
        let pixel = stack.pixel(0);
        assert_eq!((pixel.surface, pixel.height), (expected, 1), "{name}");
    }
    // A canopy covers a roof, which covers the ground. Removing each reveals exactly the next host.
    for (y, state, expected) in [
        (4, id("glass"), Surface::Ice),
        (9, id("oak_leaves"), Surface::Leaves),
        (9, BlockId::AIR, Surface::Ice),
        (4, BlockId::AIR, Surface::Earth),
        (1, BlockId::AIR, Surface::Water),
    ] {
        for x in 0..2 {
            for z in 0..2 {
                Arc::make_mut(&mut stack.layers[layer])
                    .set(cell(x, y, z), state);
            }
        }
        assert_eq!(stack.pixel(0).surface, expected);
    }
    stack
        .layers
        .fill_with(|| Arc::new(Chunk::Uniform(BlockId::AIR)));
    assert_eq!(stack.pixel(0).surface, Surface::Empty);
}

/// Arbitrary repeated edits, under-surface mining and cover writes match complete reprojection.
#[test]
fn incremental_and_complete_projection_match() {
    let blocks = rules().blocks;
    let mut stack = pool(&blocks.0);
    let mut pixels = stack.project(Mask::ALL);
    let states = [
        "dirt",
        "glass",
        "oak_planks",
        "stone_slab",
        "sand",
        "oak_leaves",
    ]
    .map(|name| {
        blocks
            .0
            .default_state(blocks.0.block_by_name(name).unwrap())
    });
    let mut seed = 1234567_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 8
    };
    for _ in 0..40 {
        let mut dirty = Mask::default();
        for _ in 0..10 {
            let index = next() as usize % Chunk::VOLUME;
            let local = LocalPos::from_index(index).unwrap();
            let layer = (-ChunkPos::MIN_Y) as usize - (next() % 3) as usize;
            let state = states[next() as usize % states.len()];
            Arc::make_mut(&mut stack.layers[layer]).set(local, state);
            let writes = [
                (index as u16, CellEdit::Set(state)),
                (index as u16, CellEdit::SetOverlay(state)),
                (index as u16, CellEdit::RemoveOverlay),
            ];
            let mask = Mask::from(writes.as_slice());
            assert_eq!(mask.indices().count(), 1);
            dirty |= mask;
        }
        let projected = stack.project(dirty);
        for index in dirty.indices() {
            pixels[index] = projected[index];
        }
        assert_eq!(pixels, stack.project(Mask::ALL));
    }
}

/// Probe all four quadrants of a seam, including the last footprint of negative chunks.
#[test]
fn negative_boundaries_do_not_transpose_wrap_or_extrapolate() {
    let mut map = ExploredMap::default();
    for z in [-33_i32, -32, -1, 0, 31, 32] {
        for x in [-33_i32, -32, -1, 0, 31, 32] {
            let (chunk, cell) = ChunkPos::from_world(IVec3::new(x, 0, z));
            let key = chunk.0.xz();
            let local = cell.as_ivec3();
            let index =
                (local.x / 2 + local.z / 2 * SIDE).cast_unsigned() as usize;
            let pixels = map
                .tiles
                .entry(key)
                // Use the same builder defaults as a newly subscribed tile.
                .or_insert_with(|| Tile::builder().build())
                .pixels
                .get_or_insert_with(|| Box::new([Pixel::default(); AREA]));
            pixels[index] = Pixel {
                height: (3 * x + z) as i16,
                surface: Surface::Grass,
                biome: Biome::Meadow,
            };
            let pixel = IVec2::new(x.div_euclid(2), z.div_euclid(2));
            assert_eq!(
                map.row(pixel, 1).next().flatten().unwrap().0.height,
                (3 * x + z) as i16
            );
        }
    }
    for edge in [i32::MIN / 2 - 1, i32::MAX / 2 + 1] {
        assert!(map.row(IVec2::splat(edge), 1).next().flatten().is_none());
    }
}

/// Exercise a long walk and a discontinuous jump, including churn in both bounded tables.
#[test]
fn ten_thousand_columns_keep_only_bounded_history_and_work() {
    let mut map = ExploredMap::default();
    let mut buckets = 0;
    let mut waiting = 0;
    for x in 0..10_000 {
        let key = IVec2::new(x, -x);
        map.center = Some(key);
        map.install(key, u64::from(x.cast_unsigned()));
        let tile = map.tiles.get_mut(&key).unwrap();
        tile.pixels = Some(Box::new(
            [Pixel {
                surface: Surface::Sand,
                ..default()
            }; AREA],
        ));
        tile.current = true;
        if x >= 8 {
            map.retire(key - IVec2::new(8, -8));
        }
        buckets = buckets.max(map.tiles.capacity().next_power_of_two());
        waiting = waiting.max(map.waiting.capacity().next_power_of_two());
        assert!(map.tiles.len() <= ExploredMap::CAPACITY);
        assert!(map.waiting.len() <= map.tiles.len());
    }
    assert!(!map.tiles.contains_key(&IVec2::ZERO));
    assert_eq!(map.tiles.len(), ExploredMap::CAPACITY);
    // Force a completely live pending set and a jump to the other end of the world.
    for i in 0..4096 {
        let key = IVec2::new(-i, i);
        map.center = Some(key);
        map.install(key, u64::from(i.cast_unsigned()));
        buckets = buckets.max(map.tiles.capacity().next_power_of_two());
        waiting = waiting.max(map.waiting.capacity().next_power_of_two());
    }
    let center = IVec2::new(i32::MIN / Chunk::SIZE, i32::MAX / Chunk::SIZE);
    map.center = Some(center);
    map.install(center, 12345);
    assert!(map.waiting.contains(&center));
    assert_eq!(map.waiting.len(), ExploredMap::CAPACITY);
    let pixels = ExploredMap::CAPACITY * size_of::<[Pixel; AREA]>();
    let estimate = pixels
        + buckets * (size_of::<(IVec2, Tile)>() + 1)
        + waiting * (size_of::<IVec2>() + 1)
        + size_of::<ExploredMap>();
    eprintln!(
        "map tile={} bytes, pixel cap={pixels}, tile buckets={buckets}, pending buckets={waiting}, estimated bytes={estimate}",
        size_of::<Tile>()
    );
    assert_eq!(pixels, 2 * 1024 * 1024);
    assert!(estimate < 4 * 1024 * 1024);
    map.clear();
    assert!(
        map.tiles.is_empty()
            && map.waiting.is_empty()
            && map.running.is_empty()
    );
}

/// A complete mirror is the only input to the projection; no world generator is installed.
fn mirror() -> App {
    let mut app = App::new();
    let blocks = rules().blocks;
    let stack = pool(&blocks.0);
    app.add_plugins(MinimalPlugins)
        .init_resource::<ChunkMap>()
        .init_resource::<ExploredMap>()
        .insert_resource(blocks)
        .add_systems(Update, |mut projection: MapProjection<'_, '_>| {
            projection.advance(|_| Some(0))
        });
    let world = app.world_mut();
    world.spawn((LocalPlayer, Transform::default()));
    for (y, chunk) in (ChunkPos::MIN_Y..ChunkPos::MAX_Y).zip(stack.layers) {
        RemoteChunks(world).install_snapshot(
            ChunkPos(IVec3::new(0, y, 0)),
            ChunkRevision(0),
            chunk,
        );
    }
    world
        .resource_mut::<ChunkMap>()
        .0
        .set_biomes(IVec2::ZERO, stack.biomes);
    app
}

/// Continuous local edits must leave a turn for new terrain even with one free worker.
#[test]
fn one_free_worker_alternates_edits_and_new_tiles() {
    let mut app = mirror();
    let world = app.world_mut();
    let stack = pool(&world.resource::<Blocks>().0);
    for (y, chunk) in (ChunkPos::MIN_Y..ChunkPos::MAX_Y).zip(stack.layers) {
        RemoteChunks(world).install_snapshot(
            ChunkPos(IVec3::new(1, y, 0)),
            ChunkRevision(0),
            chunk,
        );
    }
    world
        .resource_mut::<ChunkMap>()
        .0
        .set_biomes(IVec2::X, stack.biomes);
    {
        let mut map = world.resource_mut::<ExploredMap>();
        map.install(IVec2::ZERO, 0);
        let tile = map.tiles.get_mut(&IVec2::ZERO).unwrap();
        tile.current = true;
        tile.pixels = Some(Box::new([Pixel::default(); AREA]));
        map.install(IVec2::X, 0);
        // Hold the other slots indefinitely, independently of machine speed.
        for x in 2..=4 {
            let key = IVec2::new(x, 0);
            map.install(key, 0);
            map.waiting.remove(&key);
            let ticket = map.tiles[&key].ticket.unwrap();
            map.running.insert(
                key,
                Job {
                    ticket,
                    mask: Mask::ALL,
                    task: AsyncComputeTaskPool::get()
                        .spawn(std::future::pending()),
                },
            );
        }
    }
    app.update();
    {
        let mut map = app.world_mut().resource_mut::<ExploredMap>();
        assert!(map.running.remove(&IVec2::ZERO).is_some());
        // Free the only slot, then immediately enqueue another edit on the busy tile.
        map.edit(IVec2::ZERO, 0, &[(0, CellEdit::RemoveOverlay)]);
    }
    app.update();
    let map = app.world().resource::<ExploredMap>();
    assert!(map.running.contains_key(&IVec2::X));
    assert!(map.waiting.contains(&IVec2::ZERO));
}

/// Never dispatch or publish on the strength of a cache ticket after its authority disappeared.
#[test]
fn stale_subscription_cannot_start_or_publish_work() {
    let mut app = mirror();
    app.update();
    let world = app.world_mut();
    let key = IVec2::ZERO;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !world.resource::<ExploredMap>().running[&key]
        .task
        .is_finished()
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    // Simulate an ordered close before the finished worker gets polled.
    world
        .run_system_once(|mut projection: MapProjection<'_, '_>| {
            projection.advance(|_| None);
        })
        .unwrap();
    assert!(!world.resource::<ExploredMap>().tiles.contains_key(&key));
    world.resource_mut::<ExploredMap>().install(key, 1);
    // The mirror still advertises a different sequence, so the queued job is stale too.
    app.update();
    assert!(
        !app.world()
            .resource::<ExploredMap>()
            .running
            .contains_key(&key)
    );
}

/// Skip the shared sky prefix once while still requiring every layer to be installed.
#[test]
fn captures_trim_empty_sky_without_shifting_heights() {
    let mut app = mirror();
    let world = app.world_mut();
    world
        .run_system_once(|terrain: Terrain<'_, '_>| {
            let materials =
                Arc::new(Materials::from(terrain.blocks.0.as_ref()));
            let stack = terrain.capture(IVec2::ZERO, &materials).unwrap();
            assert_eq!(stack.layers.len(), (-ChunkPos::MIN_Y) as usize);
            assert_eq!(stack.pixel(0).height, -1);
        })
        .unwrap();
    let top = ChunkPos(IVec3::Y * (ChunkPos::MAX_Y - 1));
    let entity = world.resource::<ChunkMap>().0[&top];
    world.entity_mut(entity).remove::<ChunkData>();
    world
        .run_system_once(|terrain: Terrain<'_, '_>| {
            let materials =
                Arc::new(Materials::from(terrain.blocks.0.as_ref()));
            assert!(terrain.capture(IVec2::ZERO, &materials).is_none());
        })
        .unwrap();
}

/// An edit arriving twice inside consecutive jobs must be rescued; old work cannot outlive a close.
#[test]
fn overlapping_revisions_publish_other_pixels_and_rescue_the_hot_one() {
    let mut app = mirror();
    let key = IVec2::ZERO;
    let blocks = &app.world().resource::<Blocks>().0;
    let deck =
        blocks.default_state(blocks.block_by_name("oak_planks").unwrap());
    app.update();
    let start = Instant::now();
    for revision in 0..2 {
        let edits = [(
            0,
            CellEdit::Set(if revision == 0 { deck } else { BlockId::AIR }),
        )];
        let world = app.world_mut();
        assert!(RemoteChunks(world).apply_delta(
            ChunkPos::default(),
            ChunkRevision(revision),
            ChunkRevision(revision + 1),
            &edits
        ));
        world.resource_mut::<ExploredMap>().edit(key, 0, &edits);
        while !app.world().resource::<ExploredMap>().running[&key]
            .task
            .is_finished()
        {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        app.update();
        let map = app.world().resource::<ExploredMap>();
        assert_eq!(
            map.row(IVec2::ONE, 1).next().flatten().unwrap().0.surface,
            Surface::Water
        );
        if revision == 0 {
            assert!(map.row(key, 1).next().flatten().is_none());
        }
    }
    // A highly contended runner can exhaust the 100 µs safety budget before the rescan.
    while app
        .world()
        .resource::<ExploredMap>()
        .row(key, 1)
        .next()
        .flatten()
        .is_none()
    {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.update();
    }
    let map = app.world().resource::<ExploredMap>();
    assert_eq!(
        map.row(key, 1).next().flatten().unwrap().0.surface,
        Surface::Water
    );
    app.world_mut()
        .resource_mut::<ExploredMap>()
        .install(key, 1);
    // The new ticket must agree with the live subscription when it is dispatched.
    app.world_mut()
        .run_system_once(|mut projection: MapProjection<'_, '_>| {
            projection.advance(|_| Some(1));
        })
        .unwrap();
    let mut map = app.world_mut().resource_mut::<ExploredMap>();
    assert_eq!(map.running.len(), 1);
    map.retire(key);
    assert!(map.running.is_empty());
    assert!(!map.row(key, 1).next().flatten().unwrap().1);
    map.clear();
    assert!(map.row(key, 1).next().flatten().is_none());
}

/// Install the HUD with a real image asset store, while leaving the window backend absent.
fn hud() -> App {
    use crate::{CameraMode, InventoryMenu, Look};
    use bevy::{state::app::StatesPlugin, time::TimeUpdateStrategy};
    let mut app = mirror();
    app.add_plugins((AssetPlugin::default(), StatesPlugin, MinimapHud))
        .init_asset::<Image>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(17),
        ))
        .init_resource::<CameraMode>()
        .init_resource::<InventoryMenu>()
        .insert_resource(voxel_world::RemoteWorld)
        .insert_state(voxel_core::GameState::InGame);
    let world = app.world_mut();
    let id = world
        .query_filtered::<Entity, With<LocalPlayer>>()
        .single(world)
        .unwrap();
    world.entity_mut(id).insert(Look::default());
    app.finish();
    app.cleanup();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let map = app.world().resource::<ExploredMap>();
        if map.row(IVec2::ZERO, 1).next().flatten().is_some() && !map.repaint {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    app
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
        *world.query::<&mut crate::Look>().single_mut(world).unwrap() =
            crate::Look {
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
    // Fill every visible cell and both shading borders. The central column stays on the actual mirror.
    let mut map = world.resource_mut::<ExploredMap>();
    for z in -4..=4 {
        for x in -4..=4 {
            let key = IVec2::new(x, z);
            if key != IVec2::ZERO {
                let pixels = Box::new(std::array::from_fn(|i| Pixel {
                    height: (i % 11) as i16,
                    surface: [
                        Surface::Grass,
                        Surface::Stone,
                        Surface::Water,
                        Surface::Leaves,
                    ][i % 4],
                    biome: Biome::Plains,
                }));
                map.tiles.insert(
                    key,
                    Tile::builder()
                        .pixels(Some(pixels))
                        .current(x >= -3)
                        .build(),
                );
            }
        }
    }
    let blocks = &world.resource::<Blocks>().0;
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
            world.get_mut::<crate::Look>(player).unwrap().yaw += 0.01;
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
    let mut app = mirror();
    let key = IVec2::ZERO;
    let edits: Vec<_> =
        (0..16).map(|i| (i * 2, CellEdit::RemoveOverlay)).collect();
    app.update();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut previous = 0;
    for revision in 0..64 {
        let world = app.world_mut();
        assert!(RemoteChunks(world).apply_delta(
            ChunkPos::default(),
            ChunkRevision(revision),
            ChunkRevision(revision + 1),
            &edits
        ));
        world.resource_mut::<ExploredMap>().edit(key, 0, &edits);
        while !world.resource::<ExploredMap>().running[&key]
            .task
            .is_finished()
        {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        app.update();
        let count = app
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
