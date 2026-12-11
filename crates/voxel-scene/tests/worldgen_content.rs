//! Compiles shipped settings through the loading transition and verifies terrain generation.

use std::time::{Duration, Instant};

use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    Blocks, ContentFailure, VoxelAssetsPlugin, WorldgenSettings,
};
use voxel_scene::VoxelScenePlugin;
use voxel_state::{AfterLoading, GameState, WorldSeed};
use voxel_world::{ChunkEntity, Generator, VoxelWorldPlugin, WorldgenConfig};

const PACK_SETTINGS: &str =
    include_str!("../../../assets/content/data/horizon/worldgen/settings.json");

/// Configures the production loading transition without opening a window or streaming chunks.
fn terrain_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                .into(),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        VoxelAssetsPlugin,
        VoxelScenePlugin,
    ))
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .insert_resource(AfterLoading(GameState::Title));
    app.finish();
    app.cleanup();
    app
}

/// Runs the loading transition to the title screen or until the app reports failure.
fn run_until_settled(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if *app.world().resource::<State<GameState>>().get() == GameState::Title
            || app.should_exit().is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "content loading timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Loads and compiles the shipped settings with an optional launch seed.
fn load_terrain(seed: Option<WorldSeed>) -> App {
    let mut app = terrain_app();
    if let Some(seed) = seed {
        app.insert_resource(seed);
    }
    run_until_settled(&mut app);
    assert!(app.should_exit().is_none());
    app
}

/// The seed and all other defaults come from the shipped settings.
#[test]
fn loads_worldgen_with_the_pack_seed() {
    let app = load_terrain(None);
    let expected: WorldgenConfig = serde_json::from_str(PACK_SETTINGS).unwrap();
    let config = app.world().resource::<Generator>().config();
    assert_eq!(config, &expected);
    assert!(
        config
            .biome_colors
            .as_ref()
            .is_some_and(|p| p.plains != p.desert && p.forest != p.snowy)
    );
}

/// Invalid worldgen is reported as a content failure without publishing a generator.
#[test]
fn invalid_worldgen_exits_with_content_failure() {
    let mut app = terrain_app();
    app.add_systems(
        OnExit(GameState::Loading),
        // Replace the pack settings after loading while keeping the normal compile system.
        (|mut settings: ResMut<'_, WorldgenSettings>| settings.0 = "{".into())
            .before(Generator::compile),
    );
    run_until_settled(&mut app);
    assert!(matches!(app.should_exit(), Some(AppExit::Error(_))));
    assert!(!app.world().contains_resource::<Generator>());
    assert!(
        app.world()
            .resource::<ContentFailure>()
            .0
            .contains("invalid worldgen settings JSON")
    );
}

/// A launch seed replaces only the seed when compiling the pack's generator.
#[test]
fn loads_worldgen_with_the_requested_seed() {
    let app = load_terrain(Some(WorldSeed(-42)));
    let mut expected: WorldgenConfig =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    expected.seed = -42;
    assert_eq!(app.world().resource::<Generator>().config(), &expected);
}

/// Pins the shipped world's block names and property values independently of registry IDs.
#[test]
fn watershed_generation_reproduces_the_reference_chunks() {
    use std::fmt::Write;
    use voxel_block::BlockId;
    use voxel_chunk::{Chunk, ChunkPos, LocalPos};
    use voxel_worldgen::{GeneratorVersion, TerrainGenerator};

    let app = load_terrain(Some(WorldSeed(20_261_128)));
    let registry = &app.world().resource::<Blocks>().0;
    let serial = app.world().resource::<Generator>();
    assert_eq!(serial.config().generator_version, GeneratorVersion::V2);
    let keys: Vec<_> = (0..registry.state_count())
        .map(|i| {
            let id = BlockId(u16::try_from(i).unwrap());
            let def = registry.block_of(id);
            let mut key = def.name.to_string();
            for (name, _) in &def.properties {
                write!(
                    key,
                    "[{name}={}]",
                    registry.property(id, name).unwrap()
                )
                .unwrap();
            }
            key.push('\0');
            key
        })
        .collect();
    let ground_cover = registry
        .tag(&"horizon:ground_cover".parse().unwrap())
        .unwrap();
    // Hash semantic keys so adding a block to the registry cannot change the fingerprints by itself.
    let digest = |chunk: &Chunk, include_plants: bool| {
        (0..Chunk::VOLUME).fold(0xcbf2_9ce4_8422_2325u64, |hash, i| {
            let id = chunk.get(LocalPos::from_index(i).unwrap());
            // Loose stones and branches decorate the surface like plants.
            let decoration =
                registry.has_tag(id, ground_cover) || registry.is_loose(id);
            let id = if !include_plants && decoration {
                BlockId::AIR
            } else {
                id
            };
            keys[usize::from(id.0)].bytes().fold(hash, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            })
        })
    };
    let positions = [
        IVec3::new(0, -1, 0),
        IVec3::new(-1, 1, -1),
        IVec3::new(1, 1, -1),
        IVec3::new(0, 2, 0),
    ]
    .map(ChunkPos);
    let chunks = positions.map(|pos| serial.generate(pos));
    // Preserve the original watershed fingerprints beneath the ground cover.
    assert_eq!(
        chunks.each_ref().map(|chunk| digest(chunk, false)),
        [
            0xa36d_6362_57d1_6bbc,
            0x1042_59ad_88c0_3e90,
            0x5306_e4d7_f5c4_e59a,
            0x692f_2dd0_dfd9_2325
        ]
    );
    let fingerprints = chunks.each_ref().map(|chunk| digest(chunk, true));
    assert_eq!(
        fingerprints,
        [
            0xa36d_6362_57d1_6bbc,
            0x6b96_23b9_3642_597f,
            0xf93c_12ed_1d2e_f011,
            0x692f_2dd0_dfd9_2325
        ]
    );
    // Packs that omit the optional meadow still generate their original plants and pickups.
    let mut previous = serial.config().clone();
    previous.habitats.as_mut().expect("shipped habitats").meadow = None;
    let previous = TerrainGenerator::new(previous, registry).unwrap();
    assert_eq!(
        positions.map(|pos| digest(&previous.generate(pos), true)),
        [
            0xa36d_6362_57d1_6bbc,
            0x603b_cb15_ec4d_b6f0,
            0x345c_1a4f_3aa7_ab90,
            0x692f_2dd0_dfd9_2325
        ]
    );
    let parallel =
        &TerrainGenerator::new(serial.config().clone(), registry).unwrap();
    std::thread::scope(|scope| {
        let jobs: Vec<_> = positions
            .iter()
            .rev()
            .map(|&pos| scope.spawn(move || parallel.generate(pos)))
            .collect();
        for (job, expected) in jobs.into_iter().zip(fingerprints.iter().rev()) {
            assert_eq!(digest(&job.join().unwrap(), true), *expected);
        }
    });
}

/// Installing presentation after simulation reuses the existing world plugin.
#[test]
fn scene_attaches_to_a_headless_world() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin));
    // Keep these presentation-type assertions in the client dependency graph.
    let chunk = app.world_mut().spawn(ChunkEntity).id();
    assert!(app.world().get::<Visibility>(chunk).is_none());
    assert!(!app.world().contains_resource::<AssetServer>());
    assert!(!app.world().contains_resource::<Assets<Mesh>>());
    assert!(!app.world().contains_resource::<Assets<Image>>());
    app.add_plugins(VoxelScenePlugin);
    assert!(app.is_plugin_added::<voxel_scene::DroppedItemPlugin>());
}
