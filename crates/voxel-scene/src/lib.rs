//! Client presentation of the streamed voxel world.

mod biomes;
mod drops;
mod eye;
mod fog;
mod horizon;
mod light_volume;
mod lighting;
mod mesh;
mod mining;
mod sky;
mod stats;
mod translucent;
mod vegetation;
mod visibility;
mod weather;
pub use weather::WeatherPreset;

use bevy::prelude::*;
use voxel_core::GameState;
use voxel_world::{ChunkMap, StreamingSet, VoxelWorldPlugin};

pub use drops::{
    DropPlayback, DroppedItemPlugin, ItemModels, ItemPose, ItemRenderer,
    ItemVisual, LightFrom,
};
// World-space water effects follow the same active anchor as visible terrain.
pub use eye::RenderAnchor;
pub use horizon::HorizonCoverage;
pub use lighting::{ChunkIllumination, LightDemand};
// Both water effects consume only worker results accepted by the scene.
pub use mesh::{ChunkMeshes, MeshSeq, MeshTask, WaterFlows, WaterImpacts};
// Players can request mining feedback without linking the GPU particle implementation.
pub use mining::MiningDebris;
pub use stats::StreamingQueues;
pub use translucent::{SortTask, TranslucentQuads};
pub use visibility::{
    FaceCulling, SectionCensus, SectionCulling, TerrainOrder,
};

/// Installs client presentation for the streamed voxel world.
pub struct VoxelScenePlugin;

impl Plugin for VoxelScenePlugin {
    /// Installs the simulation and attaches biome, fog, mesh and lighting presentation.
    fn build(&self, app: &mut App) {
        app.init_resource::<voxel_render::BiomeWindow>()
            .add_systems(OnExit(GameState::InGame), biomes::clear);
        if !app.is_plugin_added::<VoxelWorldPlugin>() {
            app.add_plugins(VoxelWorldPlugin);
        }
        app.add_plugins((
            DroppedItemPlugin,
            weather::WeatherPlugin,
            horizon::HorizonPlugin,
        ))
        .init_resource::<voxel_render::FogSettings>()
        .init_resource::<sky::SkyColumns>()
        .add_observer(sky::SkyColumns::unload)
        .add_observer(sky::SkyColumns::update_edits)
        .add_systems(
            OnExit(GameState::InGame),
            sky::SkyColumns::clear.after(ChunkMap::leave),
        )
        .add_systems(
            PostUpdate,
            eye::update_eye
                .after(bevy::transform::TransformSystems::Propagate)
                .before(voxel_render::RenderSet::Exposure)
                .run_if(in_state(GameState::InGame)),
        )
        .add_systems(
            Update,
            (
                biomes::paint_biomes
                    .in_set(StreamingSet::Apply)
                    .run_if(resource_exists::<voxel_render::BiomeMap>),
                fog::publish_fog,
                light_volume::feed_light_volume
                    .after(StreamingSet::Apply)
                    .run_if(
                        resource_exists::<voxel_render::ColoredLightVolume>,
                    ),
                (
                    sky::SkyColumns::initialize,
                    ChunkMeshes::update_visibility,
                    MeshTask::apply,
                    vegetation::PlantPatch::update,
                    MeshTask::dispatch,
                    StreamingQueues::report_initial_load,
                    SortTask::start,
                    SortTask::apply,
                )
                    .chain()
                    .in_set(StreamingSet::Apply),
            ),
        );
    }
}
