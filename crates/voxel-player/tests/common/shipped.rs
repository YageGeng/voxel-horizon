//! Headless player integration fixture backed by the shipped content pack.
use std::time::{Duration, Instant};

use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::input::InputPlugin;
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_assets::{ContentFailure, VoxelAssetsPlugin};
use voxel_player::VoxelPlayerPlugin;
use voxel_scene::DroppedItemPlugin;
use voxel_state::{GameState, WorldSeed};
use voxel_world::{ChunkMap, Generator};

/// Loads real block models, tags and items and allows gameplay input without a window backend.
pub fn player_app(seed: WorldSeed) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/../../assets", env!("CARGO_MANIFEST_DIR")),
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
    ))
    // Gathering scenarios exercise the actual regional scatter, palette and drop tables.
    .add_systems(OnExit(GameState::Loading), Generator::compile)
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .init_resource::<ChunkMap>()
    .insert_resource(seed)
    .insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(100),
    ));
    app.finish();
    app.cleanup();
    let start = Instant::now();
    while *app.world().resource::<State<GameState>>().get() != GameState::InGame
    {
        app.update();
        assert!(
            app.world().get_resource::<ContentFailure>().is_none(),
            "shipped content failed to load: {:?}",
            app.world().get_resource::<ContentFailure>()
        );
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "content load timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // Only the ECS window exists; no display, window backend or renderer is launched.
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions {
            grab_mode: CursorGrabMode::Locked,
            visible: false,
            ..default()
        },
    ));
    app
}
