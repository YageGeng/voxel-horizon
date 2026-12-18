//! Compiles shipped settings through the loading transition and verifies terrain generation.

use std::time::{Duration, Instant};

use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    Blocks, ContentFailure, ContentRules, VoxelAssetsPlugin, WorldgenSettings,
};
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_core::{AfterLoading, GameState, WorldSeed};
use voxel_scene::VoxelScenePlugin;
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
    assert!(config.biome_colors.as_ref().is_some_and(|p| {
        use voxel_worldgen::Biome;
        p[Biome::Plains] != p[Biome::Desert]
            && p[Biome::Forest] != p[Biome::Snowy]
    }));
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
            .contains("invalid worldgen settings")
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

/// Preserve the original per-property encoding so only changes to terrain move the baseline.
fn reference_fingerprints(
    registry: &BlockRegistry,
    chunks: &[Chunk; 4],
) -> [u64; 4] {
    use std::fmt::Write;

    let keys: Vec<_> = (0..registry.state_count())
        .map(|i| {
            let id = BlockId(u16::try_from(i).expect("state fits BlockId"));
            let def = registry.block_of(id);
            let mut key = def.name.to_string();
            for (name, _) in &def.properties {
                let value =
                    registry.property(id, name).expect("declared property");
                write!(key, "[{name}={value}]").expect("write to string");
            }
            key.push('\0');
            key
        })
        .collect();
    // Hash semantic keys so adding a block to the registry cannot change the fingerprints by itself.
    chunks.each_ref().map(|chunk| {
        (0..Chunk::VOLUME).fold(0xcbf2_9ce4_8422_2325u64, |hash, i| {
            let id = chunk.get(LocalPos::from_index(i).expect("in-chunk slot"));
            let key = keys.get(usize::from(id.0)).expect("registered state");
            key.bytes().fold(hash, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            })
        })
    })
}

/// Check independent client and server assemblies before pinning the shipped terrain.
#[test]
fn regional_generation_reproduces_the_reference_chunks() {
    use std::path::Path;
    use voxel_worldgen::{GeneratorVersion, TerrainGenerator};

    let seed = Some(WorldSeed(20_261_128));
    let app = load_terrain(seed);
    let registry = &app.world().resource::<Blocks>().0;
    let serial = &app.world().resource::<Generator>().0;
    assert_eq!(
        serial.config().generator_version,
        GeneratorVersion::Regional
    );
    assert_eq!(serial.config().ores.len(), 22);

    // Compile the dedicated server from disk without borrowing any client resources.
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
    let rules = ContentRules::load_dir(&root).expect("headless rules");
    let blocks = &rules.blocks.0;
    let server = Generator::from_settings(&rules.worldgen, blocks, seed)
        .expect("headless terrain");
    assert_eq!(serial.config(), server.config());
    let positions = [(0, 0), (-1, -1), (1, -1), (0, 2)].map(|(x, z)| {
        let y = serial.surface_height(x * Chunk::SIZE, z * Chunk::SIZE);
        assert_eq!(
            y,
            server.0.surface_height(x * Chunk::SIZE, z * Chunk::SIZE)
        );
        ChunkPos(IVec3::new(x, y.div_euclid(Chunk::SIZE), z))
    });
    let chunks = positions.map(|pos| serial.generate(pos));
    let headless = positions.map(|pos| server.generate(pos));

    // A reed in the reference area keeps the overlay comparison from passing on empty input.
    assert!(chunks.iter().any(|chunk| chunk.visuals().is_some()));
    // Numeric IDs are local to each registry. Include all properties and overlay positions.
    let overlays = |chunk: &Chunk, registry: &BlockRegistry| {
        chunk
            .visuals()
            .into_iter()
            .flat_map(|v| v.entries())
            .map(|(index, id)| (index, registry.state_name(id)))
            .collect::<Vec<_>>()
    };
    for ((client, server), pos) in chunks.iter().zip(&headless).zip(positions) {
        for index in 0..Chunk::VOLUME {
            let cell = LocalPos::from_index(index).expect("in-chunk slot");
            let client_names = registry.state_name(client.get(cell));
            let server_names = blocks.state_name(server.get(cell));
            assert_eq!(client_names, server_names, "{pos:?} cell {index}");
        }
        let client_overlays = overlays(client, registry);
        let server_overlays = overlays(server, blocks);
        assert_eq!(client_overlays, server_overlays, "{pos:?}");
    }

    // Start cold on both sides. Chunk equality within one registry also checks overlays.
    for (config, blocks, reference) in [
        (serial.config(), registry, &chunks),
        (server.config(), blocks, &headless),
    ] {
        let parallel = &TerrainGenerator::new(config.clone(), blocks)
            .expect("cold generator");
        std::thread::scope(|scope| {
            let jobs: Vec<_> = positions
                .iter()
                .rev()
                .map(|&pos| scope.spawn(move || parallel.generate(pos)))
                .collect();
            for (job, expected) in jobs.into_iter().zip(reference.iter().rev())
            {
                assert_eq!(&job.join().expect("chunk worker"), expected);
            }
        });
    }

    // Revision 13 replaces the uniform rock, sand beds and cave clusters with local geology.
    let fingerprints = reference_fingerprints(registry, &chunks);
    assert_eq!(fingerprints, reference_fingerprints(blocks, &headless));
    let expected = [
        6284361085364238860,
        15522381928357207184,
        1674728222746196851,
        8437841630382452867,
    ];
    assert_eq!(fingerprints, expected);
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
