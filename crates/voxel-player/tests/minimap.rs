//! Public projection, work scheduling, history and frame costs on an installed client mirror.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use bevy::{
    camera::visibility::VisibilityPlugin,
    ecs::system::RunSystemOnce,
    image::{CompressedImageFormats, ImageLoader},
    mesh::skinning::SkinnedMeshInverseBindposes,
    prelude::*,
    state::app::StatesPlugin,
    tasks::{AsyncComputeTaskPool, TaskPoolBuilder},
    time::TimeUpdateStrategy,
};
use voxel_assets::{Blocks, ContentRules};
use voxel_block::{
    BlockDataFile, BlockId, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, TagEntry, TagFile, TextureRef, TextureTable,
};
use voxel_chunk::{Biome, BiomeTile, CellEdit, Chunk, ChunkPos, LocalPos};
use voxel_core::AnimalKind;
use voxel_player::{
    AnimalTarget, CameraMode, ExploredMap, InventoryMenu, LocalPlayer, Look,
    MapPixel, MapProjection, MapSurface as Surface, MenuControls, MinimapHud,
    Screen,
};
use voxel_world::{ChunkData, ChunkMap, ChunkRevision, RemoteChunks, Rock};

/// The flooded chunk layer of a default mirror column. Its top cell, [`BASE`] - 1, is the
/// water surface, and the air layer below it keeps the pool off the world floor at Y = 0.
const POOL: i32 = 1;

/// The air layer directly above the pool, where tests build decks, beds and canopies.
const DECK: ChunkPos = ChunkPos(IVec3::new(0, POOL + 1, 0));

/// Height of the first cell in [`DECK`]; a deck cell at local Y = `y` projects to `BASE + y`.
const BASE: i16 = ((POOL + 1) * Chunk::SIZE) as i16;

/// One player, installed columns and a real background projector. There is no terrain generator.
struct Mirror {
    app: App,
    player: Entity,
}

impl From<Blocks> for Mirror {
    /// Install the chosen registry before resolving water or compiling the map materials.
    fn from(blocks: Blocks) -> Self {
        // Give this test binary one worker so a queued barrier can hold outstanding snapshots.
        AsyncComputeTaskPool::get_or_init(|| {
            TaskPoolBuilder::new().num_threads(1).build()
        });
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
}

impl Mirror {
    /// Load the unmodified pack for the ordinary projection and HUD tests.
    fn new() -> Self {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        Self::from(
            ContentRules::load_dir(&root)
                .expect("shipped map materials")
                .blocks,
        )
    }

    /// Bake one pack tag against shipped block data without editing the shared pack.
    fn with_tag(tag: &str, member: &str) -> Self {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        // Reuse one complete cube for water's six faces and the real block data for collision.
        let cube = BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/stone"}}}"#,
        )
        .expect("cube state");
        let mut models = HashMap::new();
        for name in ["block", "cube", "cube_all", "stone"] {
            let path =
                root.join(format!("assets/horizon/models/block/{name}.json"));
            let file = std::fs::read(path).expect(name);
            models.insert(
                format!("block/{name}").parse().expect(name),
                serde_json::from_slice::<ModelFile>(&file).expect(name),
            );
        }
        let textures = TextureTable(HashMap::from([(
            "block/stone".parse().expect("texture id"),
            TextureRef { base_layer: 0 },
        )]));
        let mut data = BTreeMap::new();
        let mut states = BTreeMap::new();
        for name in ["water", "limestone_raw", member] {
            let path = root.join(format!("data/horizon/block/{name}.json"));
            let file = std::fs::read(path).expect(name);
            data.insert(
                name.parse().expect(name),
                serde_json::from_slice::<BlockDataFile>(&file).expect(name),
            );
            states.insert(name.parse().expect(name), cube.clone());
        }
        let tags = BTreeMap::from([(
            tag.parse().expect(tag),
            TagFile {
                replace: false,
                values: vec![TagEntry::Id(member.to_owned())],
            },
        )]);
        let registry = RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&textures)
            .tags(&tags)
            .build()
            .build()
            .expect("cross-tagged map materials");
        Self::from(Blocks(Arc::new(registry)))
    }

    /// Cover the origin's four samples at one height so a majority cannot hide a wrong color.
    fn cover_origin(&mut self, y: u32, name: &str) -> MapPixel {
        let blocks = &self.app.world().resource::<Blocks>().0;
        let state = blocks.state_by_name(name).expect(name);
        let mut layer = self.layer(DECK);
        let chunk = Arc::make_mut(&mut layer.0);
        for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            chunk.set(LocalPos::new(x, y, z).expect("origin sample"), state);
        }
        self.rescan()
    }

    /// Install every layer and the biome tile with an optional water surface at Y = `BASE - 1`.
    fn install(&mut self, key: IVec2, water: bool) {
        let world = self.app.world_mut();
        let blocks = &world.resource::<Blocks>().0;
        let pool = blocks
            .default_state(blocks.block_by_name("water").expect("water block"));
        let air = Arc::new(Chunk::Uniform(BlockId::AIR));
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let chunk = if water && y == POOL {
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
            height: BASE - 1,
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
        Arc::make_mut(&mut mirror.layer(DECK).0).set(cell(0, 0, 0), id(name));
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
        let mut layer = mirror.layer(DECK);
        let bed = Arc::make_mut(&mut layer.0);
        for x in 0..2 {
            for z in 0..2 {
                bed.set(cell(x, 1, z), id(name));
                bed.set(cell(x, 2, z), id("tall_grass"));
                bed.set(cell(x, 3, z), id("torch"));
            }
        }
        let pixel = mirror.rescan();
        assert_eq!(
            (pixel.surface, pixel.height),
            (expected, BASE + 1),
            "{name}"
        );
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
                Arc::make_mut(&mut mirror.layer(DECK).0)
                    .set(cell(x, y, z), state);
            }
        }
        assert_eq!(mirror.rescan().surface, expected);
    }
    for pos in [ChunkPos(IVec3::Y * POOL), DECK] {
        mirror.layer(pos).0 = Arc::new(Chunk::Uniform(BlockId::AIR));
    }
    assert_eq!(mirror.rescan().surface, Surface::Empty);
}

/// Project only the visible rock at the winning sample, even after clues are collected.
#[test]
fn geology_map_hides_ore() {
    assert_eq!(size_of::<MapPixel>(), 4);
    assert_eq!(size_of::<Surface>(), 1);
    let mut mirror = Mirror::new();
    mirror.settle();
    let blocks = Arc::clone(&mirror.app.world().resource::<Blocks>().0);
    let id = |name: &str| blocks.state_by_name(name).expect(name);
    let mut revision = 0;
    let mut project = |edits: &[(u32, u32, u32, BlockId)]| {
        // Exercise real incremental notifications and compare with a fresh baseline after pickup.
        let writes = edits
            .iter()
            .map(|&(x, y, z, state)| {
                let index = LocalPos::new(x, y, z).unwrap().index() as u16;
                (index, CellEdit::Set(state))
            })
            .collect::<Vec<_>>();
        let world = mirror.app.world_mut();
        assert!(RemoteChunks(world).apply_delta(
            DECK,
            ChunkRevision(revision),
            ChunkRevision(revision + 1),
            &writes,
        ));
        revision += 1;
        world
            .resource_mut::<ExploredMap>()
            .edit(IVec2::ZERO, 0, &writes);
        mirror.settle();
        let pixel = mirror.pixels()[0];
        assert_eq!(pixel, mirror.rescan());
        pixel
    };
    // An ordinary rock loses to three water samples. A raised cobble deck crosses them.
    let slate = id("slate_raw");
    assert_eq!(project(&[(0, 0, 0, slate)]).surface, Surface::Water);
    let bridge = project(&[(0, 0, 0, id("slate_cobble"))]);
    assert_eq!(project(&[(1, 0, 0, id("water"))]).surface, Surface::Water);
    let winner = project(&[
        (0, 0, 0, slate),
        (1, 0, 0, id("limestone_raw")),
        (0, 0, 1, id("sand")),
        (1, 0, 1, id("grass")),
    ]);
    assert_eq!(winner.surface, Surface::Slate);
    assert_eq!(winner, bridge);
    // A taller sand column would steal the vote if different rocks split the stone vote.
    assert_eq!(project(&[(0, 1, 1, id("sand"))]), winner);
    let host_pixel = project(&[(1, 1, 0, id("limestone_raw"))]);
    assert_eq!(host_pixel.surface, Surface::Limestone);
    assert_eq!(host_pixel.height, BASE + 1);
    let ore_pixel = project(&[(1, 1, 0, id("ore_malachite[host=limestone]"))]);
    assert_eq!(ore_pixel, host_pixel);
    for clue in ["ground_malachite_nugget", "loose_slate"] {
        assert_eq!(project(&[(1, 2, 0, id(clue))]), host_pixel, "{clue}");
        assert_eq!(project(&[(1, 2, 0, BlockId::AIR)]), host_pixel);
    }
}

/// A leaf tag on the mineral must not replace either synchronized host color.
#[test]
fn geology_cross_tag_ore_keeps_its_host() {
    let mut mirror = Mirror::with_tag("leaves", "ore_malachite");
    let host = mirror.cover_origin(1, "limestone_raw");
    assert_eq!((host.surface, host.height), (Surface::Limestone, BASE + 1));
    assert_eq!(
        mirror.cover_origin(1, "ore_malachite[host=limestone]"),
        host
    );
    assert_eq!(
        mirror.cover_origin(1, "ore_malachite[host=marble]").surface,
        Surface::Marble
    );
}

/// Placing and collecting a leaf-tagged nugget must leave the entire pixel unchanged.
#[test]
fn geology_cross_tag_nugget_stays_invisible() {
    let clue = "ground_malachite_nugget";
    let mut mirror = Mirror::with_tag("leaves", clue);
    let host = mirror.cover_origin(1, "limestone_raw");
    assert_eq!(mirror.cover_origin(2, clue), host);
    assert_eq!(mirror.cover_origin(2, "air"), host);
}

/// A leaf-tagged pebble cannot raise the pixel or expose its own rock color.
#[test]
fn geology_cross_tag_pebble_stays_invisible() {
    let clue = "loose_slate";
    let mut mirror = Mirror::with_tag("leaves", clue);
    let host = mirror.cover_origin(1, "limestone_raw");
    assert_eq!(mirror.cover_origin(2, clue), host);
    assert_eq!(mirror.cover_origin(2, "air"), host);
}

/// Every rock form retains its own color when a pack also marks it as foliage.
#[test]
fn geology_cross_tag_rocks_keep_their_color() {
    for name in ["slate_raw", "slate_bricks", "slate_gravel", "slate_cobble"] {
        let mut mirror = Mirror::with_tag("leaves", name);
        assert_eq!(
            mirror.cover_origin(1, name).surface,
            Surface::Slate,
            "{name}"
        );
    }
}

/// Packs can still designate non-colliding foliage as leaves outside the geology set.
#[test]
fn non_colliding_foliage_keeps_the_leaf_tag() {
    let mut mirror = Mirror::with_tag("leaves", "fern");
    let pixel = mirror.cover_origin(1, "fern");
    assert_eq!((pixel.surface, pixel.height), (Surface::Leaves, BASE + 1));
}

/// Only raised cobble can beat three water samples, even when planks include other rocks.
#[test]
fn geology_cross_tag_planks_cannot_promote_rock_or_ore() {
    for (name, surface) in [
        ("slate_raw", Surface::Slate),
        ("slate_bricks", Surface::Slate),
        ("slate_gravel", Surface::Slate),
        ("limestone_raw", Surface::Limestone),
        ("ore_malachite", Surface::Limestone),
        ("slate_cobble", Surface::Slate),
    ] {
        let mut mirror = Mirror::with_tag("planks", name);
        let water = mirror.rescan();
        assert_eq!(water.surface, Surface::Water);
        let blocks = &mirror.app.world().resource::<Blocks>().0;
        let state = blocks.state_by_name(name).unwrap();
        Arc::make_mut(&mut mirror.layer(DECK).0)
            .set(LocalPos::new(0, 0, 0).unwrap(), state);
        let pixel = mirror.rescan();
        if name == "slate_cobble" {
            assert_eq!((pixel.surface, pixel.height), (Surface::Slate, BASE));
        } else {
            assert_eq!(pixel, water, "{name}");
        }
        // Losing a one-to-three vote must not mean the cross-tagged rock became invisible.
        assert_eq!(mirror.cover_origin(0, name).surface, surface, "{name}");
    }
}

/// A single installed tile exercises every rock form, ore host and loose clue in the pack.
#[test]
fn geology_materials_use_the_synced_host() {
    let mut mirror = Mirror::new();
    let blocks = Arc::clone(&mirror.app.world().resource::<Blocks>().0);
    let mut cases = Vec::new();
    for rock in Rock::ALL {
        for form in ["raw", "bricks", "gravel", "cobble"] {
            let name = format!("{}_{form}", rock.key());
            cases.push((blocks.state_by_name(&name).unwrap(), rock.into()));
        }
    }
    // Include non-default hosts, which cannot be resolved from a mineral's name.
    for i in 0..blocks.state_count() {
        let id = BlockId(i as u16);
        let name = blocks.block_of(id).name.path();
        if name.starts_with("ore_") {
            let host =
                Rock::try_from(blocks.property(id, "host").unwrap()).unwrap();
            cases.push((id, host.into()));
        } else if name.starts_with("loose_") || name.ends_with("_nugget") {
            cases.push((id, Surface::Water));
        }
    }
    let mut layer = mirror.layer(DECK);
    let chunk = Arc::make_mut(&mut layer.0);
    for (i, &(id, _)) in cases.iter().enumerate() {
        let x = 2 * (i as u32 % 16);
        let z = 2 * (i as u32 / 16);
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            chunk.set(LocalPos::new(x + dx, 0, z + dz).unwrap(), id);
        }
    }
    mirror.settle();
    for ((id, expected), pixel) in cases.into_iter().zip(mirror.pixels()) {
        assert_eq!(pixel.surface, expected, "{}", blocks.state_name(id));
    }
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
            // Edit the air layer below the pool, the pool itself or the deck above it.
            let pos = ChunkPos(IVec3::Y * (POOL - 1 + (next() % 3) as i32));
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
    let mut layer = mirror.layer(DECK);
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
    mirror.layer(ChunkPos(IVec3::Y * POOL)).0 =
        Arc::new(Chunk::Uniform(BlockId::AIR));
    let mut expected = Vec::new();
    for z in [-33_i32, -32, -1, 0, 31, 32] {
        for x in [-33_i32, -32, -1, 0, 31, 32] {
            let pixel = IVec2::new(x.div_euclid(2), z.div_euclid(2));
            // Keep the lowest encoded seam sample above the world floor (0).
            let h = 3 * x + z + 136;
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
            if y <= POOL { 3 } else { 2 },
            "layer {y}"
        );
    }
    drop(barrier);
    mirror.settle();
    assert_eq!(mirror.pixels()[0].height, BASE - 1);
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
            DECK,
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

impl Mirror {
    /// Allow individual tests to install real layout systems before the HUD starts.
    fn into_hud(mut self) -> App {
        let app = &mut self.app;
        // Load actual species icons and let Bevy propagate the frame's visibility to the pool.
        app.add_plugins((
            AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                    .into(),
                ..default()
            },
            StatesPlugin,
            VisibilityPlugin,
            MinimapHud,
        ))
        .init_asset::<Mesh>()
        .init_asset::<SkinnedMeshInverseBindposes>()
        .init_asset::<Image>()
        .register_asset_loader(
            ImageLoader::new(CompressedImageFormats::empty()),
        )
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(17),
        ))
        .init_resource::<CameraMode>()
        .init_resource::<InventoryMenu>()
        .insert_resource(voxel_world::RemoteWorld)
        .insert_state(voxel_core::GameState::InGame);
        app.world_mut()
            .entity_mut(self.player)
            .insert(Look::default());
        app.finish();
        app.cleanup();
        self.settle();
        // Wait out the 15 Hz redraw throttle and confirm that the map texture contains water.
        for _ in 0..6 {
            self.app.update();
        }
        let world = self.app.world_mut();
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
        self.app
    }
}

/// Give the mirror a nonzero yaw so inheriting the body's rotation cannot pass unnoticed.
fn animal(id: u64, kind: AnimalKind) -> impl Bundle {
    (
        AnimalTarget {
            id,
            kind,
            full: false,
        },
        Transform::from_rotation(Quat::from_rotation_y(1.3)),
        Visibility::Inherited,
    )
}

/// Locate the one displayed icon through the real visibility hierarchy, independent of slot order.
fn animal_icon(app: &mut App) -> Option<Entity> {
    let world = app.world_mut();
    let mut query = world.query::<(Entity, &Name, &InheritedVisibility)>();
    let mut shown = query.iter(world).filter_map(|(id, name, visibility)| {
        (name.as_str() == "Minimap animal" && visibility.get()).then_some(id)
    });
    let first = shown.next();
    assert!(shown.next().is_none(), "a stale icon survived slot reuse");
    first
}

/// Clients with only an image store must still get the generated map and heading on entry.
#[test]
fn minimap_without_asset_server_keeps_surface_and_heading() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, MinimapHud))
        .init_resource::<Assets<Image>>()
        .init_resource::<CameraMode>()
        .init_resource::<InventoryMenu>()
        .insert_resource(voxel_world::RemoteWorld)
        .insert_state(voxel_core::GameState::InGame);
    let look = Look {
        yaw: 0.75,
        pitch: 0.,
    };
    app.world_mut()
        .spawn((LocalPlayer, Transform::default(), look));
    app.world_mut().spawn(animal(1, AnimalKind::Sailbuck));
    app.update();

    let world = app.world_mut();
    let mut nodes = world.query::<(&Name, &ImageNode, &UiTransform)>();
    let images = world.resource::<Assets<Image>>();
    let mut parts = nodes
        .iter(world)
        .map(|(name, image, transform)| {
            (
                name.as_str(),
                images.get(&image.image).unwrap().size(),
                transform.rotation,
            )
        })
        .collect::<Vec<_>>();
    parts.sort_by_key(|part| part.0);
    assert_eq!(
        parts,
        [
            ("Explored surface", UVec2::splat(98), Rot2::IDENTITY),
            ("Player heading", UVec2::splat(16), Rot2::radians(-0.75)),
        ]
    );
}

/// A hidden or clipped replica must not rewrite any other slot in a full, mixed herd.
#[test]
fn animal_visibility_changes_only_its_own_slot() {
    let mut app = Mirror::new().into_hud();
    let world = app.world_mut();
    let herd: [Entity; 24] = std::array::from_fn(|i| {
        let kind = AnimalKind::ALL[i % AnimalKind::ALL.len()];
        world
            .spawn(animal(i as u64 + 1, kind))
            .insert(Transform::from_xyz(i as f32, 0., 0.))
            .id()
    });
    app.update();
    let world = app.world_mut();
    // Compare ticks by slot identity to catch even a write that restores the same value.
    let slots = world
        .query::<(Entity, &Name)>()
        .iter(world)
        .filter(|(_, name)| name.as_str() == "Minimap animal")
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    assert_eq!(slots.len(), herd.len());
    let ticks = |world: &World, id: Entity| {
        let slot = world.entity(id);
        [
            slot.get_ref::<Node>().unwrap().last_changed(),
            slot.get_ref::<ImageNode>().unwrap().last_changed(),
            slot.get_ref::<UiTransform>().unwrap().last_changed(),
            slot.get_ref::<Visibility>().unwrap().last_changed(),
        ]
    };
    let before = slots
        .iter()
        .map(|&id| (id, ticks(world, id)))
        .collect::<Vec<_>>();
    let [affected, vacant] = [0., 1.].map(|x| {
        *slots
            .iter()
            .find(|&&id| {
                world.get::<UiTransform>(id).unwrap().translation
                    == Val2::px(x, 0.)
            })
            .unwrap()
    });
    for (visibility, x, hidden) in [
        (Visibility::Hidden, 0., true),
        (Visibility::Inherited, 0., false),
        (Visibility::Inherited, 96., true),
        (Visibility::Inherited, 0., false),
    ] {
        let mut body = app.world_mut().entity_mut(herd[0]);
        body.insert(visibility);
        body.get_mut::<Transform>().unwrap().translation.x = x;
        app.update();
        let world = app.world();
        for &(id, initial) in &before {
            let current = ticks(world, id);
            assert_eq!(current[..3], initial[..3], "rewrite of slot {id}");
            assert_eq!(current[3] != initial[3], id == affected);
            assert_eq!(
                *world.get::<Visibility>(id).unwrap() == Visibility::Hidden,
                hidden && id == affected
            );
        }
    }

    // Only the departed body's slot can accept a same-frame arrival while its neighbor is hidden.
    let world = app.world_mut();
    world.entity_mut(herd[0]).insert(Visibility::Hidden);
    world.despawn(herd[1]);
    world
        .spawn(animal(25, AnimalKind::Reedheron))
        .insert(Transform::from_xyz(30., 0., 0.));
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(affected).unwrap(),
        Visibility::Hidden
    );
    assert_eq!(
        app.world().get::<UiTransform>(vacant).unwrap().translation,
        Val2::px(30., 0.)
    );
}

/// Each species reuses the same centered node between the clipped surface and the arrow.
#[test]
fn animal_species_choose_distinct_upright_images() {
    let mut app = Mirror::new().into_hud();
    let mut previous = None;
    for (kind, file) in [
        (AnimalKind::Sailbuck, "sailbuck.png"),
        (AnimalKind::Hazelcurl, "hazelcurl.png"),
        (AnimalKind::Reedheron, "reedheron.png"),
    ] {
        let animal = app.world_mut().spawn(animal(1, kind)).id();
        app.update();
        let slot = animal_icon(&mut app).expect("one visible animal");
        assert_eq!(*previous.get_or_insert(slot), slot);
        let world = app.world();
        let image = world.get::<ImageNode>(slot).unwrap().image.clone();
        let path =
            format!("content/assets/horizon/textures/gui/minimap/{file}");
        assert_eq!(image.path().unwrap().path(), std::path::Path::new(&path));
        assert_eq!(
            *world.get::<UiTransform>(slot).unwrap(),
            UiTransform::IDENTITY
        );
        let clip = world.get::<ChildOf>(slot).unwrap().parent();
        assert_eq!(world.get::<Node>(clip).unwrap().overflow, Overflow::clip());
        let siblings = world.get::<Children>(clip).unwrap();
        assert_eq!(
            world
                .get::<Name>(*siblings.first().unwrap())
                .unwrap()
                .as_str(),
            "Explored surface"
        );
        assert_eq!(
            world
                .get::<Name>(*siblings.last().unwrap())
                .unwrap()
                .as_str(),
            "Player heading"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(sprite) =
                app.world().resource::<Assets<Image>>().get(&image)
            {
                assert_eq!(sprite.size(), UVec2::splat(16));
                break;
            }
            assert!(Instant::now() < deadline, "failed to load {path}");
            app.update();
            std::thread::yield_now();
        }
        app.world_mut().despawn(animal);
        app.update();
        assert_eq!(animal_icon(&mut app), None);
    }
}

/// The full and compact map share a half-open world window even at fractional negative feet.
#[test]
fn animal_centers_scroll_and_clip_at_the_visible_edges() {
    let mut app = Mirror::new().into_hud();
    let feet = Vec3::new(-0.75, 4., -0.5);
    let world = app.world_mut();
    world
        .query_filtered::<&mut Transform, With<LocalPlayer>>()
        .single_mut(world)
        .unwrap()
        .translation = feet;
    let animal = world.spawn(animal(1, AnimalKind::Reedheron)).id();
    for scale in [1., 0.75] {
        if scale < 1. {
            let mut window = Window::default();
            window.resolution.set_physical_resolution(960, 540);
            app.world_mut().spawn((window, bevy::window::PrimaryWindow));
        }
        for (x, z, inside) in [
            (-12.25, 7.5, true),
            (-96., -96., true),
            (95.75, 95.75, true),
            (-96.25, 0., false),
            (96., 0., false),
            (0., -96.25, false),
            (0., 96., false),
        ] {
            app.world_mut()
                .get_mut::<Transform>(animal)
                .unwrap()
                .translation = feet + Vec3::new(x, 30., z);
            app.update();
            let icon = animal_icon(&mut app);
            assert_eq!(icon.is_some(), inside, "{x}, {z} at {scale}");
            if let Some(icon) = icon {
                let pose = app.world().get::<UiTransform>(icon).unwrap();
                assert_eq!(pose.translation, Val2::px(x * scale, z * scale));
            }
        }
    }
}

/// Measure actual physical pixels after layout so independent rounding cannot hide behind UI values.
#[test]
fn fractional_scale_keeps_animal_centers_on_the_surface() {
    use bevy::{
        app::{HierarchyPropagatePlugin, PropagateSet},
        camera::{ComputedCameraValues, RenderTargetInfo},
        text::FontCx,
        ui::{
            UiSystems, ui_layout_system, ui_surface::UiSurface,
            update::propagate_ui_target_cameras,
        },
        window::PrimaryWindow,
    };

    let mut mirror = Mirror::new();
    // Run Bevy's target propagation and layout without starting a renderer or a window backend.
    mirror
        .app
        .add_plugins(
            HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(
                PostUpdate,
            ),
        )
        .init_resource::<UiSurface>()
        .init_resource::<UiScale>()
        .init_resource::<FontCx>()
        .init_resource::<RemSize>()
        .add_systems(
            PostUpdate,
            (
                propagate_ui_target_cameras.in_set(UiSystems::Prepare),
                ui_layout_system,
            ),
        )
        .configure_sets(
            PostUpdate,
            PropagateSet::<ComputedUiRenderTargetInfo>::default()
                .after(propagate_ui_target_cameras)
                .before(ui_layout_system),
        );
    let mut app = mirror.into_hud();
    let world = app.world_mut();
    let window = world.spawn((Window::default(), PrimaryWindow)).id();
    let camera = world.spawn((Camera::default(), IsDefaultUiCamera)).id();
    let feet = Vec2::new(40.25, -18.5);
    world
        .spawn(animal(1, AnimalKind::Reedheron))
        .insert(Transform::from_xyz(feet.x, 0., feet.y));
    let mut worst = 0_f32;
    for (width, height) in [(960, 720), (1920, 1600)] {
        let world = app.world_mut();
        world
            .get_mut::<Window>(window)
            .unwrap()
            .resolution
            .set_physical_resolution(width, height);
        world.get_mut::<Camera>(camera).unwrap().computed =
            ComputedCameraValues {
                target_info: Some(RenderTargetInfo {
                    physical_size: UVec2::new(width, height),
                    scale_factor: 1.,
                }),
                ..default()
            };
        for scale in [1.75, 1., 1.125, 1.25, 1.5, 2.] {
            app.world_mut().resource_mut::<UiScale>().0 = scale;
            app.update();
            let icon = animal_icon(&mut app).unwrap();
            let world = app.world();
            let clip = world.get::<ChildOf>(icon).unwrap().parent();
            let children = world.get::<Children>(clip).unwrap();
            let terrain = *children.first().unwrap();
            let arrow = *children.last().unwrap();
            let center =
                |e| world.get::<UiGlobalTransform>(e).unwrap().translation;
            let size = |e| world.get::<ComputedNode>(e).unwrap().size();
            // The full texture spans 196 blocks including the two-block overscan on each edge.
            let expected = center(terrain) + feet * (size(terrain) / 196.);
            let error = (center(icon) - expected).abs().max_element();
            worst = worst.max(error);
            assert!(error < 0.001, "{width}x{height} at {scale}: {error}px");
            assert!(center(arrow).abs_diff_eq(center(terrain), 0.001));
            let edge = if height as f32 / scale < 720. {
                144.
            } else {
                192.
            };
            assert!(size(clip).abs_diff_eq(Vec2::splat(edge * scale), 0.001));
        }
    }
    eprintln!("Largest minimap projection error per axis: {worst}px");
}

/// Between terrain uploads the last overscan pixel limits scrolling, then hides a stale site.
#[test]
fn animal_icons_follow_clamped_scroll_and_teleport_recovery() {
    let mut app = Mirror::new().into_hud();
    let world = app.world_mut();
    world.spawn(animal(1, AnimalKind::Sailbuck));
    let player = world
        .query_filtered::<Entity, With<LocalPlayer>>()
        .single(world)
        .unwrap();
    let mut frame = |x, millis| {
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(millis),
        ));
        app.world_mut()
            .get_mut::<Transform>(player)
            .unwrap()
            .translation
            .x = x;
        app.update();
        animal_icon(&mut app).map(|slot| {
            app.world().get::<UiTransform>(slot).unwrap().translation
        })
    };
    assert_eq!(frame(10., 80), Some(Val2::px(-10., 0.)));
    assert_eq!(frame(13.5, 0), Some(Val2::px(-12., 0.)));
    assert_eq!(frame(15., 0), None);
    assert_eq!(frame(15., 80), Some(Val2::px(-15., 0.)));
}

/// The overlay follows the minimap in the same frame when menu or camera ownership changes.
#[test]
fn animal_icons_inherit_menu_and_spectator_visibility() {
    let mut app = Mirror::new().into_hud();
    app.world_mut().spawn(animal(1, AnimalKind::Hazelcurl));
    app.update();
    let slot = animal_icon(&mut app).expect("initial icon");
    let panel = app.world_mut().spawn_empty().id();
    app.world_mut()
        .run_system_once(
            move |mut menu: ResMut<'_, InventoryMenu>,
                  mut controls: MenuControls<'_, '_>| {
                menu.open_with(&mut controls, Screen::Modal("test"), panel);
            },
        )
        .unwrap();
    app.update();
    assert_eq!(animal_icon(&mut app), None);
    app.world_mut()
        .run_system_once(
            |mut menu: ResMut<'_, InventoryMenu>,
             mut controls: MenuControls<'_, '_>| {
                menu.close(&mut controls);
            },
        )
        .unwrap();
    app.update();
    assert_eq!(animal_icon(&mut app), Some(slot));
    app.insert_resource(CameraMode::Spectator).update();
    assert_eq!(animal_icon(&mut app), None);
    app.insert_resource(CameraMode::Player).update();
    assert_eq!(animal_icon(&mut app), Some(slot));
}

/// Heading is independent of pitch and the map image, even across vertical camera directions.
#[test]
fn turning_three_hundred_frames_never_uploads_terrain() {
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut app = Mirror::new().into_hud();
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
    let mut app = Mirror::new().into_hud();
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
                mirror.layer(ChunkPos(IVec3::new(x, DECK.0.y, z))).0 =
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
    for stage in ["baseline", "turn", "wildlife", "walk", "edit"] {
        // Fill every retained slot just for the moving-wildlife stage.
        let mut herd = Vec::new();
        // Removing only the anchor skips projection and paint on the identical app schedule.
        if stage == "baseline" {
            app.world_mut().entity_mut(player).remove::<LocalPlayer>();
        } else if stage == "turn" {
            app.world_mut().entity_mut(player).insert(LocalPlayer);
        } else if stage == "wildlife" {
            let world = app.world_mut();
            let slots = world
                .query::<&Name>()
                .iter(world)
                .filter(|n| n.as_str() == "Minimap animal")
                .count();
            for (i, kind) in
                AnimalKind::ALL.into_iter().cycle().take(slots).enumerate()
            {
                herd.push(world.spawn(animal(i as u64 + 1, kind)).id());
            }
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
            // Feed new poses outside the timer, just like the player's motion below.
            for (i, &entity) in herd.iter().enumerate() {
                world.get_mut::<Transform>(entity).unwrap().translation =
                    Vec3::new(
                        (i % 6) as f32 * 16. - 44. + (frame % 80) as f32 * 0.1,
                        0.,
                        (i / 6) as f32 * 16. - 24.,
                    );
            }
            if stage == "walk" {
                world.get_mut::<Transform>(player).unwrap().translation.x =
                    (frame % 160) as f32 * 0.125;
            }
            let mut notified = None;
            if stage == "edit" && frame % 12 == 0 && pending.is_none() {
                let state = if rev % 2 == 0 { deck } else { BlockId::AIR };
                let edit = [(0, CellEdit::Set(state))];
                assert!(RemoteChunks(world).apply_delta(
                    DECK,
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
        if matches!(stage, "baseline" | "turn" | "wildlife") {
            assert_eq!(uploads, 0);
        }
        if stage == "wildlife" {
            // A missing or invisible pool must not turn the measurement into another idle run.
            let world = app.world_mut();
            let shown = world
                .query::<(&Name, &InheritedVisibility)>()
                .iter(world)
                .filter(|(name, visible)| {
                    name.as_str() == "Minimap animal" && visible.get()
                })
                .count();
            assert!(shown > 0 && shown == herd.len());
            eprintln!("map moving wildlife: {shown} visible icons");
        }
        for entity in herd {
            app.world_mut().despawn(entity);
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
            DECK,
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
