//! Voxel Horizon: assembles the engine plugins into one game.

mod launch;

pub use launch::LaunchOptions;

use bevy::camera_controller::free_camera::FreeCameraPlugin;
use bevy::input::common_conditions::input_just_pressed;
use bevy::log::LogPlugin;
use bevy::pbr::wireframe::{WireframeConfig, WireframePlugin};
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::state::state::StateTransitionEvent;
use voxel_assets::{GameState, VoxelAssetsPlugin};
use voxel_player::{PlayerSet, VoxelPlayerPlugin};
use voxel_render::{TerrainQuality, VoxelRenderPlugin};
use voxel_world::{
    FaceCulling, SectionCulling, StreamingSet, TerrainOrder, VoxelWorldPlugin,
};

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
            // Debug triangle overlay; disabled until F6 and skipped on GPUs without line rasterization.
            WireframePlugin::default(),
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
        .insert_resource(TerrainOrder::Automatic)
        .add_systems(
            PreStartup,
            (TerrainQuality::configure_game, Self::configure_terrain),
        )
        .add_systems(Startup, Self::log_startup)
        .add_systems(Update, Self::log_state_transitions)
        .add_systems(
            Update,
            Self::cycle_wireframe.run_if(input_just_pressed(KeyCode::F6)),
        );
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

    /// Resolves the submission backend before camera creation, retaining explicit benchmark and CLI choices.
    fn configure_terrain(
        adapter: Res<'_, RenderAdapterInfo>,
        mut order: ResMut<'_, TerrainOrder>,
        mut faces: ResMut<'_, FaceCulling>,
    ) {
        if *order == TerrainOrder::Automatic {
            // Opaque terrain keeps early depth rejection, so front-to-back draws with
            // directional culling beat native batching on both Intel iGPUs and NVIDIA dGPUs.
            *order = TerrainOrder::Near;
            *faces = FaceCulling::Enabled;
        }
        tracing::info!(
            "terrain submission on {} uses {:?} order, directional culling {:?}",
            adapter.name,
            *order,
            *faces
        );
    }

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

    /// Cycles the triangle overlay: off, depth-tested, then x-ray so hidden submitted triangles show too.
    fn cycle_wireframe(mut config: ResMut<'_, WireframeConfig>) {
        (config.global, config.xray_mode) =
            match (config.global, config.xray_mode) {
                (false, _) => (true, false),
                (true, false) => (true, true),
                (true, true) => (false, false),
            };
        tracing::info!(
            "wireframe overlay {}",
            match (config.global, config.xray_mode) {
                (false, _) => "off",
                (true, false) => "on",
                (true, true) => "on (x-ray)",
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use wgpu_types::{AdapterInfo, Backend, DeviceType};

    /// Automatic resolves to near-ordered culled draws; explicit backend and face choices win.
    #[test]
    fn terrain_backend_is_resolved_before_camera_creation() {
        use DeviceType::{DiscreteGpu, IntegratedGpu};
        use FaceCulling::{Disabled, Enabled};
        use TerrainOrder::{Asset, Automatic, Native, Near};
        for (vendor, device, order, faces, expected) in [
            (0x8086, IntegratedGpu, Automatic, Disabled, (Near, Enabled)),
            (0x10de, DiscreteGpu, Automatic, Disabled, (Near, Enabled)),
            (0x1002, IntegratedGpu, Automatic, Disabled, (Near, Enabled)),
            (0x8086, IntegratedGpu, Native, Disabled, (Native, Disabled)),
            (0x8086, IntegratedGpu, Asset, Disabled, (Asset, Disabled)),
            (0x1002, DiscreteGpu, Near, Enabled, (Near, Enabled)),
        ] {
            let mut world = World::new();
            let mut info = AdapterInfo::new(device, Backend::Vulkan);
            info.vendor = vendor;
            world.insert_resource(RenderAdapterInfo::new(info));
            world.insert_resource(order);
            world.insert_resource(faces);
            world
                .run_system_once(GamePlugin::configure_terrain)
                .unwrap();
            assert_eq!(
                (
                    *world.resource::<TerrainOrder>(),
                    *world.resource::<FaceCulling>()
                ),
                expected
            );
        }
    }
}
