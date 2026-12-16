//! Voxel Horizon: assembles the engine plugins into one game.

mod launch;
mod material_sounds;
pub mod net;
pub use net::ClientNetPlugin;
mod settings;
mod water;
mod weather;

pub use launch::LaunchOptions;
pub use settings::SavedSettings;

// Capture and replay clients can install spatial sound without GamePlugin's window and renderer.
pub use material_sounds::{MaterialAudioPlugin, MaterialSounds};
pub use water::WaterAudioPlugin;

use bevy::camera_controller::free_camera::FreeCameraPlugin;
use bevy::input::common_conditions::input_just_pressed;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::mesh::allocator::MeshAllocatorSettings;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::settings::{MemoryHints, WgpuFeatures, WgpuSettings};
use bevy::state::state::StateTransitionEvent;
use voxel_assets::VoxelAssetsPlugin;
use voxel_core::GameState;
use voxel_player::{PlayerSet, VoxelPlayerPlugin};
use voxel_render::{ShaderOptions, VoxelMaterials, VoxelRenderPlugin};
use voxel_scene::{
    FaceCulling, SectionCulling, TerrainOrder, VoxelScenePlugin,
};
use voxel_ui::VoxelUiPlugin;
use voxel_world::StreamingSet;

/// Everything the game needs: Bevy defaults plus the voxel plugins.
pub struct GamePlugin;

impl Plugin for GamePlugin {
    /// Installs the engine and game plugins in dependency order.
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
                .set(RenderPlugin {
                    render_creation: Self::wgpu_settings().into(),
                    ..default()
                })
                .set(TaskPoolPlugin {
                    task_pool_options: Self::task_pools(),
                }),
            FreeCameraPlugin,
            VoxelAssetsPlugin,
            voxel_audio::VoxelAudioPlugin,
            VoxelRenderPlugin,
            VoxelScenePlugin,
            weather::WeatherAudioPlugin,
            // Only clients turn the replicated surface and spray sites into sound.
            WaterAudioPlugin,
            voxel_particles::WorldParticlePlugin,
            SectionCulling::Cull,
            VoxelUiPlugin,
            VoxelPlayerPlugin,
            voxel_avatar::AvatarPlugin,
            ClientNetPlugin,
            // Resolve player contacts after animation and authoritative edit receipts.
            MaterialAudioPlugin,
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
            (ShaderOptions::configure_game, Self::configure_terrain),
        )
        .add_systems(Startup, Self::log_startup)
        .add_systems(Update, Self::log_state_transitions)
        .add_systems(
            Update,
            // Triangle debug view on the voxel materials: lines, then x-ray, then off.
            VoxelMaterials::cycle_debug_view
                .run_if(resource_exists::<VoxelMaterials>)
                .run_if(input_just_pressed(KeyCode::F6)),
        );
        // Streaming can grow the vertex and index buffers together, briefly keeping
        // both generations alive. Split them into 16 MiB slabs to bound each copy.
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            render
                .world_mut()
                .resource_mut::<MeshAllocatorSettings>()
                .max_slab_size = 16 * 1024 * 1024;
        }
    }
}

impl GamePlugin {
    /// Workspace asset folder, fixed at compile time.
    ///
    /// ponytail: absolute source-tree path; resolve relative to the
    /// executable once the game is packaged for distribution.
    const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets");

    /// Default log filter; `RUST_LOG` overrides it at runtime.
    const LOG_FILTER: &str = "info,wgpu=error,naga=warn,sofar=warn";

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

    /// Renderer settings: Bevy's defaults, which follow the `WGPU_*` environment variables,
    /// without texture binding arrays. The game has one environment map, the sky's; with
    /// binding arrays Bevy samples it through its light probe array instead, indexing
    /// cubemaps in a loop per pixel, which took a third of an integrated GPU's frame.
    fn wgpu_settings() -> WgpuSettings {
        WgpuSettings {
            disabled_features: Some(WgpuFeatures::TEXTURE_BINDING_ARRAY),
            // Small, independently streamed horizon tiles can tip a growing mesh
            // buffer into another 256 MiB Vulkan allocation. Prefer smaller blocks
            // without changing mesh resolution, texture filtering or draw distance.
            memory_hints: MemoryHints::MemoryUsage,
            ..default()
        }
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
