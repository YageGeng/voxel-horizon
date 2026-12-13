//! Launch options and their effects on the game resources.

use bevy::{
    asset::AssetPlugin,
    image::{CompressedImageFormats, ImageLoader, ImagePlugin},
    input::InputPlugin,
    prelude::*,
    render::storage::ShaderBuffer,
    state::app::StatesPlugin,
    ui_widgets::Activate,
};
use std::{
    ffi::OsString,
    time::{Duration, Instant},
};
use voxel_assets::VoxelAssetsPlugin;
use voxel_game::LaunchOptions;
use voxel_player::{Inventory, LocalPlayer, VoxelPlayerPlugin};
use voxel_scene::{DroppedItemPlugin, FaceCulling, TerrainOrder};
use voxel_state::{GameState, WorldSeed};
use voxel_ui::LocalizedText;
use voxel_world::{ChunkMap, Generator, SaveRoot, WorldSave};

/// The title screen creates a world with the launch seed and an empty inventory.
#[test]
fn new_survival_world_uses_the_launch_seed_and_starts_empty() {
    let args = ["--seed", "42"].map(OsString::from);
    let options = LaunchOptions::parse(args.into_iter()).unwrap();
    let dir = SaveRoot(std::env::temp_dir())
        .new_folder(&format!("voxel-game-launch-{}", std::process::id()));
    let mut app = options.into_survival_app(
        (
            MinimalPlugins,
            AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                    .into(),
                ..default()
            },
            ImagePlugin::default(),
            StatesPlugin,
            InputPlugin,
            TransformPlugin,
            VoxelAssetsPlugin,
            DroppedItemPlugin,
            voxel_ui::VoxelUiPlugin,
            VoxelPlayerPlugin,
        ),
        Some(SaveRoot(dir.clone())),
    );
    // Register the asset types normally supplied by the renderer.
    // Test seed selection without waiting for a full continent to erode.
    app.add_systems(
        OnExit(GameState::Loading),
        (
            |mut pack: ResMut<'_, voxel_assets::WorldgenSettings>| {
                pack.0 = include_str!(
                    "../../voxel-worldgen/tests/fixtures/flat.json"
                )
                .into();
            },
            Generator::compile,
        )
            .chain(),
    )
    .init_resource::<ChunkMap>()
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()));
    app.finish();
    app.cleanup();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if *app.world().resource::<State<GameState>>().get() == GameState::Title
        {
            break;
        }
        assert!(app.should_exit().is_none(), "content loading failed");
        assert!(Instant::now() < deadline, "content loading timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.world().resource::<Generator>().config().seed, 42);

    // Each caption's translation key identifies the button to activate.
    for key in ["title.new", "title.create"] {
        let world = app.world_mut();
        let button = world
            .query::<(&LocalizedText, &ChildOf)>()
            .iter(world)
            .find_map(|(label, parent)| {
                (label.0 == key).then(|| parent.parent())
            })
            .unwrap_or_else(|| panic!("missing title button {key}"));
        world.trigger(Activate { entity: button });
        app.update();
    }
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
    assert_eq!(app.world().resource::<WorldSave>().level().seed, 42);
    let world = app.world_mut();
    let inventory = world
        .query_filtered::<&Inventory, With<LocalPlayer>>()
        .single(world)
        .expect("local player spawned");
    assert_eq!(*inventory, Inventory::default());
    std::fs::remove_dir_all(dir).expect("remove the temporary world");
}

/// Both spellings accept the full signed range, including zero.
#[test]
fn accepts_signed_seeds() {
    let high =
        LaunchOptions::parse([OsString::from("--seed=2147483648")].into_iter())
            .expect("Veloren seed");
    assert_eq!(
        high.into_app(()).world().resource::<WorldSeed>().0,
        i32::MIN
    );
    for seed in [i32::MIN, -42, 0, 42, i32::MAX] {
        for args in [
            vec!["--seed".into(), seed.to_string()],
            vec![format!("--seed={seed}")],
        ] {
            let options =
                LaunchOptions::parse(args.into_iter().map(OsString::from))
                    .unwrap();
            assert_eq!(
                options.into_app(()).world().resource::<WorldSeed>().0,
                seed
            );
        }
    }
}

/// A missing or unrepresentable seed must stop startup.
#[test]
fn rejects_invalid_seeds() {
    for args in [
        vec!["--seed"],
        vec!["--seed="],
        vec!["--seed", "abc"],
        vec!["--seed", "--native-terrain"],
        // Unsigned Veloren seeds through u32::MAX are valid.
        vec!["--seed=4294967296"],
        vec!["--seed", "-2147483649"],
    ] {
        assert!(
            LaunchOptions::parse(args.iter().map(OsString::from)).is_err(),
            "{args:?}"
        );
    }
}

/// Renderer switches and world seeds can be combined without affecting one another.
#[test]
fn keeps_seed_and_renderer_choices_independent() {
    let defaults = LaunchOptions::parse(std::iter::empty())
        .unwrap()
        .into_app(());
    assert!(!defaults.world().contains_resource::<WorldSeed>());
    assert!(!defaults.world().contains_resource::<TerrainOrder>());
    assert!(!defaults.world().contains_resource::<FaceCulling>());
    let args = [
        "--face-culling",
        "--seed",
        "42",
        "--native-terrain",
        "--seed=-7",
    ];
    let options =
        LaunchOptions::parse(args.map(OsString::from).into_iter()).unwrap();
    let app = options.into_app(());
    assert_eq!(app.world().resource::<WorldSeed>().0, -7);
    assert_eq!(
        *app.world().resource::<TerrainOrder>(),
        TerrainOrder::Native
    );
    assert_eq!(
        *app.world().resource::<FaceCulling>(),
        FaceCulling::Disabled
    );
}
