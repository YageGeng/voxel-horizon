//! Loads content folders headlessly and checks the resulting resources.

use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::{ShaderBuffer, ShaderBufferData};
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    BlockTextures, Blocks, ContentFailure, GameState, Hotbar,
    VoxelAssetsPlugin, WorldgenSettings,
};

fn app_for(dir: &str) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/{dir}", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        VoxelAssetsPlugin,
    ));
    // bevy_render registers the PNG loader in windowed apps; headless
    // tests register it themselves.
    // bevy_render owns the storage buffer asset type too.
    app.init_asset::<ShaderBuffer>();
    app.register_asset_loader(
        ImageLoader::new(CompressedImageFormats::empty()),
    );
    app.finish();
    app.cleanup();
    app
}

/// Updates until the app enters `InGame`, exits, or gives up.
fn run_until_settled(app: &mut App) {
    for _ in 0..500 {
        app.update();
        let in_game = *app.world().resource::<State<GameState>>().get()
            == GameState::InGame;
        if in_game || app.should_exit().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn real_content_reaches_in_game() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
    let blocks = app.world().resource::<Blocks>();
    // 16 content blocks plus air.
    assert_eq!(blocks.0.block_count(), 17);
    assert_eq!(app.world().resource::<Hotbar>().0.len(), 9);
    // Placement may replace water and tall grass.
    let replaceable = blocks.0.tag(&"horizon:replaceable".parse().unwrap());
    let replaceable = replaceable.expect("replaceable tag");
    for name in ["water", "tall_grass"] {
        let state = blocks
            .0
            .default_state(blocks.0.block_by_name(name).unwrap());
        assert!(blocks.0.has_tag(state, replaceable), "{name}");
    }
    assert_eq!(app.world().resource::<WorldgenSettings>().0.seed, 20261128);
    let textures = app.world().resource::<BlockTextures>().clone();
    let image = app
        .world()
        .resource::<Assets<Image>>()
        .get(&textures.array)
        .unwrap();
    // 15 still textures plus 8 water frames.
    assert_eq!(image.texture_descriptor.size.depth_or_array_layers, 23);
    // One `[frames, frame_ms]` pair of u32 per layer.
    let animations = app
        .world()
        .resource::<Assets<ShaderBuffer>>()
        .get(&textures.animations)
        .unwrap();
    assert!(matches!(
        animations.data,
        ShaderBufferData::Initialized { buffer_size, .. } if buffer_size == 23 * 8
    ));
}

#[test]
fn broken_content_exits_with_error() {
    let mut app = app_for("tests/fixtures/broken");
    run_until_settled(&mut app);
    assert!(matches!(app.should_exit(), Some(AppExit::Error(_))));
    let failure = app.world().resource::<ContentFailure>();
    assert_eq!(
        failure.0,
        "block `horizon:granite`: texture `horizon:block/granite` not found"
    );
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::Loading
    );
}

/// Readme and note files inside a pack are ignored.
#[test]
fn notes_files_in_pack_are_ignored() {
    let mut app = app_for("tests/fixtures/notes");
    run_until_settled(&mut app);
    assert_eq!(
        app.world()
            .get_resource::<ContentFailure>()
            .map(|f| f.0.clone()),
        None
    );
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
}
