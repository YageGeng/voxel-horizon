//! Voxel rendering: block and item materials, mesh conversion, the sky, shader options with
//! post-processing and eye adaptation.

mod biome_map;
mod classic;
mod environment;
mod lighting;
mod material;
mod mesh;
mod mining;
mod options;
mod pipeline;
mod water;

use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use voxel_state::{DayTime, GameState};

pub use biome_map::{BiomeMap, BiomeWindow};
pub use classic::ClassicView;
pub use environment::{
    BorderFog, CameraEnvironment, DayTimeVisuals, Daylight, EyeAdaptation,
    FogBuffer, FogSettings, HeightLayer, SkyFrame, SkyLight, TerrainFog,
};
pub use lighting::{
    ColoredLightUploads, ColoredLightVolume, HandLight, HeldLight, LightCodes,
    ScreenSpaceOcclusion, StateLight,
};
pub use material::{
    DebugView, FogLayers, ItemSurface, VoxelExt, VoxelFeatures, VoxelMaterial,
    VoxelMaterials, WaterFeatures,
};
pub use mesh::{
    FaceDirections, FaceRanges, IndexRuns, IntoEditableMesh, MeshBuffersExt,
    MissingPaint, PACKED_VERTEX, SortableMesh, TerrainFaces,
};
pub use mining::{CrackTarget, MiningCracks};
pub use options::{
    AntiAliasing, AtmosphereOptions, AutoProfile, Choices, ColoredLight,
    LightingOptions, Occlusion, OptionDomain, OptionValue, PostOptions,
    ShaderOption, ShaderOptions, ShaderProfile, ShadowCascades, ShadowMapSize,
    ShadowOptions, ShaftQuality, SoftShadows, ToneMapper, UnknownProfile,
    WaterOptions, WaterReflections,
};
pub use pipeline::{LightShafts, ScaledFrame};
pub use water::{
    WaterCaustics, WaterGpu, WaterPixelEstimates, WaterRegion,
    WaterSceneBindings,
};

/// Systems that prepare render resources when the world starts.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum RenderSet {
    /// Creates [`VoxelMaterials`] and the environment.
    Materials,
    /// Publish the shared visual clock after gameplay and before lighting consumers.
    Sky,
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
            biome_map::upload::register(render);
        }
        bevy::shader::load_shader_library!(app, "biome_grid.wesl");
        bevy::shader::load_shader_library!(app, "cell_light.wesl");
        bevy::shader::load_shader_library!(app, "classic.wesl");
        bevy::shader::load_shader_library!(app, "fog_layers.wesl");
        bevy::shader::load_shader_library!(app, "screen_motion.wesl");
        bevy::shader::load_shader_library!(app, "voxel_biome.wesl");
        bevy::shader::load_shader_library!(app, "water_normals.wesl");
        bevy::shader::load_shader_library!(app, "water_optics.wesl");
        bevy::shader::load_shader_library!(app, "water_surface.wesl");
        app.add_plugins((
            MaterialPlugin::<VoxelMaterial>::default(),
            classic::ClassicPlugin,
            mining::MiningOverlayPlugin,
            water::WaterPlugin,
            environment::SkyProbePlugin,
            pipeline::ShaderPipelinePlugin,
            options::ShaderOptionsPlugin,
            lighting::LightingPlugin,
        ))
        .init_resource::<DayTime>()
        .init_resource::<SkyFrame>()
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
            SkyFrame::update.in_set(RenderSet::Sky),
        )
        .add_systems(
            PostUpdate,
            // After the cameras move and before transforms propagate, so the sky keeps up.
            (
                Daylight::light.run_if(
                    resource_changed::<SkyFrame>
                        .or_eager(any_match_filter::<Added<DirectionalLight>>)
                        .or_eager(resource_exists_and_changed::<ShaderOptions>),
                ),
                SkyLight::follow.run_if(
                    resource_exists::<SkyLight>.and_then(
                        resource_changed::<SkyFrame>
                            .or_eager(
                                resource_exists_and_changed::<ShaderOptions>,
                            )
                            .or_eager(resource_added::<SkyLight>),
                    ),
                ),
                environment::SkyDome::follow,
                environment::VoidSkirt::follow
                    .run_if(resource_exists::<FogSettings>.and_then(
                        any_with_component::<environment::VoidSkirt>,
                    )),
            )
                .after(RenderSet::Sky)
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
