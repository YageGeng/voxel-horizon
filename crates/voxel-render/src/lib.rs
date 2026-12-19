//! Voxel rendering: block and item materials, mesh conversion, the sky, shader options with
//! post-processing and eye adaptation.

mod classic;
mod environment;
mod lighting;
mod material;
mod mesh;
mod mining;
mod options;
mod pipeline;
mod terrain_map;
mod water;

use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use voxel_core::{DayTime, GameState};

pub use classic::ClassicView;
pub use environment::{
    BorderFog, CameraEnvironment, CameraPose, DayTimeVisuals, Daylight,
    EyeAdaptation, FogBuffer, FogSettings, ForecastCache, HeightLayer,
    SkyClouds, SkyFrame, SkyLight, TerrainFog, WeatherFrame, WeatherMap,
};
pub use lighting::{
    ColoredLightUploads, ColoredLightVolume, HandLight, HeldLight, LightCodes,
    ScreenSpaceOcclusion, StateLight,
};
// Horizon materials specialize the same terrain lighting and fog as voxel faces.
pub use material::{
    DebugView, FogLayers, ItemSurface, TerrainFeatures, VoxelExt,
    VoxelFeatures, VoxelMaterial, VoxelMaterials, WaterFeatures,
};
pub use mesh::{
    FaceDirections, FaceRanges, IndexRuns, IntoEditableMesh, IntoPlantMesh,
    MeshBuffersExt, MissingPaint, PACKED_VERTEX, SortableMesh, TerrainFaces,
};
pub use mining::{CrackTarget, MiningCracks};
pub use options::{
    AntiAliasing, AtmosphereOptions, AutoProfile, Choices, CloudQuality,
    ColoredLight, HorizonDistance, LightingOptions, Occlusion, OptionDomain,
    OptionValue, PostOptions, ShaderOption, ShaderOptions, ShaderProfile,
    ShadowCascades, ShadowMapSize, ShadowOptions, ShaftQuality, SoftShadows,
    TerrainLighting, ToneMapper, UnknownProfile, WaterOptions,
    WaterReflections,
};
pub use pipeline::{LightShafts, ScaledFrame};
pub use terrain_map::upload::ImageLayer;
pub use terrain_map::{BiomeMap, BiomeWindow, HeightMap, HeightPatch};
pub use water::{
    UNDERWATER_ATTENUATION_PASS, WaterCaustics, WaterGpu, WaterPixelEstimates,
    WaterRegion, WaterSceneBindings,
};

/// Systems that prepare render resources when the world starts.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum RenderSet {
    /// Creates [`VoxelMaterials`] and the environment.
    Materials,
    /// Publish the shared visual clock after gameplay and before lighting consumers.
    Sky,
    /// Sample local weather after the solar clock and before any lighting passes.
    Weather,
    /// Resolve hand sources before local shadow views and transforms are updated.
    Hands,
    /// Adapts world cameras' exposure to the light around their eye; systems that report
    /// that light run before it.
    Exposure,
}

/// Registers the terrain and item materials, the shader options and stages, and sets up the
/// materials and the sky on entering `InGame`.
pub struct VoxelRenderPlugin;

impl Plugin for VoxelRenderPlugin {
    /// Registers material libraries shared by terrain and world-space effects before their pipelines compile.
    #[expect(
        clippy::mem_forget,
        reason = "Bevy retains its embedded shader library for the render app's lifetime"
    )]
    fn build(&self, app: &mut App) {
        // Terrain colors use subresource writes after the initial texture allocation.
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            terrain_map::upload::register(render);
        }
        bevy::shader::load_shader_library!(app, "biome_grid.wesl");
        bevy::shader::load_shader_library!(app, "cell_light.wesl");
        bevy::shader::load_shader_library!(app, "classic.wesl");
        bevy::shader::load_shader_library!(app, "fog_layers.wesl");
        bevy::shader::load_shader_library!(app, "screen_motion.wesl");
        bevy::shader::load_shader_library!(app, "voxel_biome.wesl");
        bevy::shader::load_shader_library!(app, "water_normals.wesl");
        bevy::shader::load_shader_library!(app, "water_optics.wesl");
        bevy::shader::load_shader_library!(app, "water_sharing.wesl");
        bevy::shader::load_shader_library!(app, "water_surface.wesl");
        bevy::shader::load_shader_library!(app, "weather_sky.wesl");
        app.add_plugins((
            MaterialPlugin::<VoxelMaterial>::default(),
            MaterialPlugin::<environment::CloudLayer>::default(),
            classic::ClassicPlugin,
            mining::MiningOverlayPlugin,
            water::WaterPlugin,
            environment::SkyProbePlugin,
            pipeline::ShaderPipelinePlugin,
            options::ShaderOptionsPlugin,
            lighting::LightingPlugin,
        ))
        .add_systems(
            OnEnter(GameState::InGame),
            environment::CloudLayer::spawn.after(RenderSet::Materials),
        )
        .init_resource::<DayTime>()
        .init_resource::<SkyFrame>()
        .init_resource::<WeatherFrame>()
        // Stable GPU bindings survive world exit. Only scenes publish a ForecastCache.
        .init_resource::<WeatherMap>()
        .add_message::<ImageLayer>()
        .configure_sets(PostUpdate, RenderSet::Weather.after(RenderSet::Sky))
        // The terrain upload and its shadow bound must reach the same render frame.
        .add_systems(
            PostUpdate,
            VoxelMaterials::follow_peak
                .before(bevy::asset::AssetEventSystems)
                .run_if(resource_exists::<VoxelMaterials>.and_then(resource_exists_and_changed::<HeightMap>)),
        )
        // Upload the texture and its origin in the same extraction frame, including
        // standalone renderers that initialize materials without a gameplay state.
        .add_systems(
            PostUpdate,
            environment::WeatherUpload::follow
                .after(RenderSet::Weather)
                .before(bevy::asset::AssetEventSystems)
                .run_if(resource_exists::<ForecastCache>),
        )
        .add_systems(
            OnEnter(GameState::InGame),
            (
                VoxelMaterials::create,
                CameraEnvironment::spawn_sky,
                environment::SkyDome::spawn,
            )
                .in_set(RenderSet::Materials),
        )
        .add_systems(
            PostUpdate,
            // Network and local simulation both publish the authoritative time before this.
            // Standalone renderers can also supply a fixed time without a game state.
            (SkyFrame::update, CameraPose::update).in_set(RenderSet::Sky),
        )
        .add_systems(
            PostUpdate,
            // After the cameras move and before transforms propagate, so the sky keeps up.
            (
                Daylight::light.run_if(
                    resource_changed::<SkyFrame>
                        .or_eager(resource_changed::<WeatherFrame>)
                        .or_eager(any_match_filter::<Added<DirectionalLight>>)
                        .or_eager(resource_exists_and_changed::<ShaderOptions>),
                ),
                SkyLight::follow.run_if(resource_exists::<SkyLight>),
                environment::SkyDome::follow,
                environment::CloudLayer::follow,
                environment::VoidSkirt::follow
                    .run_if(resource_exists::<FogSettings>.and_then(
                        any_with_component::<environment::VoidSkirt>,
                    )),
            )
                .after(RenderSet::Weather)
                .before(bevy::transform::TransformSystems::Propagate)
                .run_if(in_state(GameState::InGame)),
        )
        .add_systems(
            Update,
            // Worlds publish fog settings; scenes without them, such as the render tests,
            // have no border to fade into the void.
            environment::VoidSkirt::spawn.run_if(
                in_state(GameState::InGame)
                    .and_then(resource_exists::<FogSettings>)
                    .and_then(resource_exists::<VoxelMaterials>)
                    .and_then(not(
                        any_with_component::<environment::VoidSkirt>,
                    )),
            ),
        )
        .add_systems(
            PostUpdate,
            // After the world reports the light around the eye: the cave factor eases
            // first, then the frame's fog is composed from it.
            (
                CameraEnvironment::follow_cave
                    .run_if(resource_exists::<FogSettings>),
                FogBuffer::follow.after(RenderSet::Sky).run_if(
                    resource_exists::<FogBuffer>
                        .and_then(resource_exists::<FogSettings>),
                ),
            )
                .chain()
                .in_set(RenderSet::Exposure),
        );
    }
}
