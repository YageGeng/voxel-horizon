//! Headless checks of the client presentation systems and capture scenarios.
mod material_sounds;
mod shoreline;
mod water;

use std::time::{Duration, Instant};

use bevy::{
    image::{CompressedImageFormats, ImageLoader},
    prelude::*,
    render::storage::ShaderBuffer,
    state::app::StatesPlugin,
};
use voxel_assets::VoxelAssetsPlugin;
use voxel_audio::{GAME_LISTENER, VoxelAudioPlugin};
use voxel_core::{DayTime, GameState};
use voxel_player::CameraMode;
use voxel_render::{CameraEnvironment, WeatherFrame};
use voxel_world::ChunkMap;

/// Load the real pack and mixer with a single listener and no device or renderer.
fn audio_client(plugin: impl Plugin, isolated: bool) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                .into(),
            ..default()
        },
        ImagePlugin::default(),
        TransformPlugin,
        StatesPlugin,
        VoxelAssetsPlugin,
        VoxelAudioPlugin,
    ))
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .init_resource::<CameraMode>()
    .init_resource::<ChunkMap>()
    .init_resource::<WeatherFrame>();
    DayTime::configure(&mut app);
    // Timed surveys should include only the feature's own systems, without HRTF or mixing.
    if isolated {
        app.world_mut()
            .resource_mut::<Schedules>()
            .remove(PostUpdate);
    }
    app.add_plugins(plugin);
    app.finish();
    app.cleanup();
    let deadline = Instant::now() + Duration::from_secs(15);
    while *app.world().resource::<State<GameState>>().get() != GameState::InGame
    {
        assert!(Instant::now() < deadline, "loading audio pack");
        app.update();
        std::thread::yield_now();
    }
    let world = app.world_mut();
    world.resource_mut::<WeatherFrame>().exposed = true;
    let camera = world
        .spawn((
            Camera::default(),
            CameraEnvironment::default(),
            GAME_LISTENER,
        ))
        .id();
    (app, camera)
}
