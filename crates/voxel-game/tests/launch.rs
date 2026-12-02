//! Launch options and their effects on the game resources.

use bevy::{
    asset::AssetPlugin,
    image::{CompressedImageFormats, ImageLoader, ImagePlugin},
    prelude::*,
    render::storage::ShaderBuffer,
    state::app::StatesPlugin,
};
use std::{
    ffi::OsString,
    time::{Duration, Instant},
};
use voxel_assets::{GameState, Generator, VoxelAssetsPlugin, WorldSeed};
use voxel_game::LaunchOptions;
use voxel_world::{FaceCulling, TerrainOrder};

/// Loads the production pack through the executable's launch path without creating a GPU or window.
#[test]
fn launch_seed_reaches_the_loaded_generator() {
    let args = ["--seed", "42"].map(OsString::from);
    let options = LaunchOptions::parse(args.into_iter()).unwrap();
    let mut app = options.into_app((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                .into(),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        VoxelAssetsPlugin,
    ));
    // Register the asset types normally supplied by the renderer.
    app.init_asset::<ShaderBuffer>()
        .register_asset_loader(ImageLoader::new(
            CompressedImageFormats::empty(),
        ));
    app.finish();
    app.cleanup();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if *app.world().resource::<State<GameState>>().get()
            == GameState::InGame
        {
            break;
        }
        assert!(app.should_exit().is_none(), "content loading failed");
        assert!(Instant::now() < deadline, "content loading timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.world().resource::<Generator>().0.config().seed, 42);
}

/// Both spellings accept the full signed range, including zero.
#[test]
fn accepts_signed_seeds() {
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
        vec!["--seed=2147483648"],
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
