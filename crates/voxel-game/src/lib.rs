//! Voxel Horizon: assembles the engine plugins into one game.

use bevy::camera_controller::free_camera::FreeCameraPlugin;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::state::state::StateTransitionEvent;
use voxel_assets::{GameState, VoxelAssetsPlugin};
use voxel_player::{PlayerSet, VoxelPlayerPlugin};
use voxel_render::{TerrainQuality, VoxelRenderPlugin};
use voxel_world::{SectionCulling, StreamingSet, VoxelWorldPlugin};

/// Everything the game needs: Bevy defaults plus the voxel plugins.
pub struct GamePlugin;

impl Plugin for GamePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            DefaultPlugins
                .set(LogPlugin {
                    filter: GamePlugin::LOG_FILTER.into(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Voxel Horizon".into(),
                        ..default()
                    }),
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: GamePlugin::ASSETS.into(),
                    ..default()
                })
                .set(TaskPoolPlugin {
                    task_pool_options: Self::task_pools(),
                }),
            FreeCameraPlugin,
            VoxelAssetsPlugin,
            VoxelRenderPlugin,
            VoxelWorldPlugin,
            SectionCulling::Cull,
            VoxelPlayerPlugin,
        ))
        // Player edits land before streaming, so remesh requests start in
        // the same frame. Streaming reads the anchor's GlobalTransform,
        // which Bevy propagates in PostUpdate: anchor moves take effect
        // one frame later.
        .configure_sets(
            Update,
            (
                PlayerSet::Input,
                PlayerSet::Camera,
                PlayerSet::Interact,
                StreamingSet::Plan,
            )
                .chain(),
        )
        .add_systems(PreStartup, TerrainQuality::configure_game)
        .add_systems(Startup, Self::log_startup)
        .add_systems(Update, Self::log_state_transitions);
    }
}

impl GamePlugin {
    /// Workspace asset folder, fixed at compile time.
    ///
    /// ponytail: absolute source-tree path; resolve relative to the
    /// executable once the game is packaged for distribution.
    const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets");

    /// Default log filter; `RUST_LOG` overrides it at runtime.
    const LOG_FILTER: &str = "info,wgpu=error,naga=warn";

    /// Task pools for a streaming world: chunk generation and meshing run on
    /// the async compute pool, so it gets most cores instead of Bevy's
    /// default quarter (capped at four threads).
    fn task_pools() -> TaskPoolOptions {
        let mut options = TaskPoolOptions::default();
        options.async_compute.percent = 0.5;
        options.async_compute.max_threads = usize::MAX;
        options
    }

    /// Logs the build version, log filter and background worker count.
    pub(crate) fn log_startup() {
        let workers = bevy::tasks::AsyncComputeTaskPool::try_get()
            .map_or(0, |pool| pool.thread_num());
        tracing::info!(
            "voxel-horizon {} starting: log filter `{}`, {} chunk workers",
            env!("CARGO_PKG_VERSION"),
            GamePlugin::LOG_FILTER,
            workers
        );
    }

    /// Logs every `GameState` transition.
    pub(crate) fn log_state_transitions(
        mut transitions: MessageReader<'_, '_, StateTransitionEvent<GameState>>,
    ) {
        for t in transitions.read() {
            tracing::info!("game state: {:?} -> {:?}", t.exited, t.entered);
        }
    }
}
