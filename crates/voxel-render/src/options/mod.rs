//! Shader options: the live rendering parameters the settings screen edits, grouped by the
//! screen's categories, with the four presets and a value catalog that reads and writes them.

mod atmosphere;
mod catalog;
mod lighting;
mod post;
mod profile;
mod shadows;
mod water;

use bevy::ecs::query::QueryData;
use bevy::light::{
    CascadeShadowConfig, DirectionalLightShadowMap, ShadowFilteringMethod,
};
use bevy::pbr::ScreenSpaceTransmission;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use typed_builder::TypedBuilder;

use crate::material::{FogLayers, ItemSurface, VoxelFeatures, WaterFeatures};
use crate::{
    CameraEnvironment, ClassicView, LightShafts, VoxelMaterial, VoxelMaterials,
    WaterCaustics,
};
use crate::{EyeAdaptation, RenderSet};
use post::{ActiveCameras, PostView};

pub use atmosphere::{
    AtmosphereOptions, CloudQuality, HorizonDistance, ShaftQuality,
};
pub use catalog::{Choices, OptionDomain, OptionValue, ShaderOption};
pub use lighting::{ColoredLight, LightingOptions, Occlusion, TerrainLighting};
pub use post::{AntiAliasing, PostOptions, ToneMapper};
pub use profile::{AutoProfile, ShaderProfile, UnknownProfile};
pub use shadows::{ShadowCascades, ShadowMapSize, ShadowOptions, SoftShadows};
pub use water::{WaterOptions, WaterReflections};

/// Applies shader options to world cameras, suns, the shadow atlas, camera exposure, the
/// voxel and item materials, and the material family each item draws with.
pub(crate) struct ShaderOptionsPlugin;

impl Plugin for ShaderOptionsPlugin {
    /// In `PostUpdate`, after gameplay spawned and toggled cameras and before the frame is
    /// extracted: applies options to cameras and suns as they change or spawn, resets the TAA
    /// history of cameras switched on, and adapts exposure. In `Update`: recompiles the voxel
    /// and item materials with the features the options use and moves items between
    /// material families. An observer gives each new item its material.
    fn build(&self, app: &mut App) {
        app.init_resource::<AutoProfile>()
            .add_observer(ItemSurface::on_add)
            .add_systems(
                PostUpdate,
                (
                    ShaderOptions::apply_changes.run_if(
                        resource_exists::<ShaderOptions>.and_then(
                            resource_changed::<ShaderOptions>
                                .or_eager(any_match_filter::<Added<CameraEnvironment>>)
                                .or_eager(any_match_filter::<Added<DirectionalLight>>),
                        ),
                    ),
                    ActiveCameras::reset_taa_history,
                    EyeAdaptation::adapt.in_set(RenderSet::Exposure).run_if(
                        resource_exists::<ShaderOptions>.and_then(
                            (|options: Res<'_, ShaderOptions>| options.post.eye_adaptation)
                                .or_eager(resource_changed::<ShaderOptions>)
                                .or_eager(any_match_filter::<Added<EyeAdaptation>>),
                        ),
                    ),
                ),
            )
            .add_systems(
                Update,
                (
                    ShaderOptions::apply_to_materials.run_if(
                        resource_exists::<ShaderOptions>.and_then(
                            resource_changed::<ShaderOptions>
                                .or_eager(resource_added::<VoxelMaterials>),
                        ),
                    ),
                ),
            );
    }
}

/// The rendering parameters in effect, grouped like the shader settings screen. Field names
/// are part of the settings file format, so new categories get a field of their own instead
/// of renaming or growing an existing one.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Resource, TypedBuilder)]
#[reflect(Resource, Default)]
pub struct ShaderOptions {
    /// Sun shadow map budget.
    pub shadows: ShadowOptions,
    /// Light the voxel shaders add beyond Bevy's PBR.
    pub lighting: LightingOptions,
    /// Fog layers, light shafts and fog density.
    pub atmosphere: AtmosphereOptions,
    /// Anti-aliasing, bloom, exposure and color grading.
    pub post: PostOptions,
    /// Water surface optics, caustics and reflections.
    pub water: WaterOptions,
    /// Whether the world renders like the classic game, with every effect above off: set by
    /// [`Self::classic`] while shaders are switched off, never by a preset. Reflection, and
    /// so the settings file, never sees it: only the shaders switch turns it on.
    #[builder(default)]
    #[reflect(ignore)]
    pub classic: bool,
}

/// The components of a world camera that shader options set.
#[derive(QueryData)]
#[query_data(mutable)]
pub(crate) struct CameraOptions {
    /// Anti-aliasing, sharpening, bloom and grading.
    view: PostView,
    /// Light shafts, while on.
    shafts: Option<&'static LightShafts>,
    /// The scene color copy water optics read, while on.
    transmission: Option<&'static ScreenSpaceTransmission>,
    /// Underwater caustics, while on.
    caustics: Option<&'static WaterCaustics>,
    /// Shadow filtering, temporal while the sun casts soft shadows.
    shadow_filter: Option<&'static ShadowFilteringMethod>,
    /// Screen-space ambient occlusion, while on.
    occlusion: Option<&'static crate::ScreenSpaceOcclusion>,
    /// Whether the camera renders classic now.
    classic: Has<ClassicView>,
}

impl Default for ShaderOptions {
    /// The low preset: keys a settings file leaves out, including options later versions
    /// add, fall back to the cheapest values.
    fn default() -> Self {
        ShaderProfile::Low.options()
    }
}

impl ShaderOptions {
    /// Brings hand-edited values back into their domains, replacing NaN with the option's
    /// default. Returns whether anything changed.
    pub fn repair(&mut self) -> bool {
        let defaults = Self::default();
        let mut repaired = false;
        for option in ShaderOption::ALL {
            let before = option.get(self);
            let start = match before {
                OptionValue::Number(value) if value.is_nan() => {
                    option.get(&defaults)
                },
                value => value,
            };
            option.set(self, start);
            let after = option.get(self);
            // NaN never equals itself, so a replaced NaN always counts as a repair.
            if after != before {
                tracing::warn!(
                    "settings: shader option {:?} value {:?} is out of range, using {:?}",
                    option,
                    before,
                    after
                );
                repaired = true;
            }
        }
        repaired
    }

    /// The options while shaders are switched off: the classic game's look, every effect
    /// off, native resolution and no anti-aliasing.
    #[must_use]
    pub fn classic() -> Self {
        let mut options = ShaderProfile::Low.options();
        options.classic = true;
        let lighting = &mut options.lighting;
        lighting.emission = false;
        lighting.ambient = false;
        lighting.held_light = false;
        lighting.local_shadows = false;
        lighting.occlusion = Occlusion::Off;
        lighting.colored_light = ColoredLight::Off;
        let atmosphere = &mut options.atmosphere;
        atmosphere.cave_fog = false;
        atmosphere.morning_mist = false;
        atmosphere.sun_glow = false;
        atmosphere.clouds = CloudQuality::Flat;
        atmosphere.horizon = HorizonDistance::Off;
        atmosphere.light_shafts = ShaftQuality::Off;
        let post = &mut options.post;
        post.anti_aliasing = AntiAliasing::Off;
        post.bloom = 0.0;
        post.sharpening = 0.0;
        post.eye_adaptation = false;
        post.render_scale = 1.0;
        options.water = WaterOptions {
            detail: false,
            caustics: false,
            reflections: WaterReflections::Sky,
        };
        options
    }

    /// Picks the game's options once, after GPU initialization and before any world view
    /// spawns: an explicitly inserted set wins, otherwise the adapter's preset.
    pub fn configure_game(
        mut commands: Commands<'_, '_>,
        adapter: Res<'_, RenderAdapterInfo>,
        requested: Option<Res<'_, Self>>,
    ) {
        let auto = ShaderProfile::from(adapter.device_type);
        commands.insert_resource(AutoProfile(auto));
        tracing::info!(
            "rendering on {} suggests the {:?} shader preset",
            adapter.name,
            auto
        );
        if requested.is_none() {
            commands.insert_resource(auto.options());
        }
    }

    /// The voxel shader features these options use. Exposure-relative light is compiled in
    /// only when eye adaptation or exposure compensation can move exposure away from EV 13;
    /// at EV 13 its scale is exactly 1. The sun glow is the cheap stand-in for light shafts,
    /// which scatter the same sunlight, so it is compiled out while shafts run. Caustics and
    /// screen-space reflections are drawn by the water optics path, so they need its detail.
    #[must_use]
    pub fn features(&self) -> VoxelFeatures {
        // Classic rendering compiles none of the effects, whatever the other fields hold.
        if self.classic {
            return VoxelFeatures::classic();
        }
        let atmosphere = &self.atmosphere;
        let water = &self.water;
        VoxelFeatures::builder()
            .emission(self.lighting.emission)
            .colored_light(self.lighting.colored_light != ColoredLight::Off)
            .held_light(self.lighting.held_light)
            .ambient(self.lighting.ambient)
            .terrain(self.lighting.terrain)
            .exposure(
                self.post.eye_adaptation
                    || self.post.exposure_compensation.abs() > f32::EPSILON,
            )
            .fog(FogLayers {
                cave: atmosphere.cave_fog,
                mist: atmosphere.morning_mist,
                sun_glow: atmosphere.sun_glow
                    && atmosphere.light_shafts == ShaftQuality::Off,
            })
            .water(WaterFeatures {
                caustics: water.detail && water.caustics,
                ssr_steps: if water.detail {
                    water.reflections.steps()
                } else {
                    0
                },
            })
            .build()
    }

    /// Compiles the voxel materials with only the features the options use; runs after the
    /// options change or the materials are created. Changing them re-specializes the voxel
    /// pipelines once.
    pub(crate) fn apply_to_materials(
        options: Res<'_, Self>,
        materials: Option<Res<'_, VoxelMaterials>>,
        mut assets: ResMut<'_, Assets<VoxelMaterial>>,
    ) {
        if let Some(materials) = materials {
            materials.set_features(&mut assets, options.features());
        }
    }

    /// Moves every world camera, sun and the shadow atlas to the options after they change,
    /// and cameras and suns spawned this frame to the current ones. Scenes without options
    /// keep the cameras they built.
    pub(crate) fn apply_changes(
        options: Res<'_, Self>,
        map: Option<ResMut<'_, DirectionalLightShadowMap>>,
        mut suns: Query<
            '_,
            '_,
            (&mut DirectionalLight, &mut CascadeShadowConfig),
        >,
        mut cameras: Query<'_, '_, (Ref<'_, CameraEnvironment>, CameraOptions)>,
        mut commands: Commands<'_, '_>,
    ) {
        let all = options.is_changed();
        let mut new_sun = false;
        let anti_aliasing = options.post.anti_aliasing;
        for (mut light, cascades) in &mut suns {
            if all || light.is_added() {
                options.shadows.apply_sun(
                    cascades,
                    light.reborrow(),
                    anti_aliasing,
                );
                // The day turns shadows back on with shaders on; see `Daylight::light`.
                if options.classic {
                    light.shadow_maps_enabled = false;
                }
                new_sun = true;
            }
        }
        if let Some(mut map) = map
            && (all || new_sun)
        {
            options.shadows.apply_map(map.reborrow());
        }
        for (environment, camera) in &mut cameras {
            if all || environment.is_added() {
                let entity = camera.view.entity;
                ClassicView::apply(
                    options.classic,
                    entity,
                    camera.classic,
                    &mut commands,
                );
                options.atmosphere.apply_shafts(
                    entity,
                    camera.shafts,
                    &mut commands,
                );
                options.water.apply_camera(
                    entity,
                    camera.transmission,
                    camera.caustics,
                    &mut commands,
                );
                options.lighting.apply_camera(
                    entity,
                    camera.occlusion,
                    &mut commands,
                );
                let filter = options.shadows.filtering(anti_aliasing);
                if camera.shadow_filter != Some(&filter) {
                    commands.entity(entity).insert(filter);
                }
                options
                    .post
                    .apply(camera.view, options.classic, &mut commands);
            }
        }
    }

    /// Whether the effects these options turn on follow the light around the eye: eye
    /// adaptation and cave fog. The world reads that light only then.
    #[must_use]
    pub fn reads_eye_light(&self) -> bool {
        self.post.eye_adaptation || self.atmosphere.cave_fog
    }

    /// The preset these options equal, if any.
    #[must_use]
    pub fn profile(&self) -> Option<ShaderProfile> {
        ShaderProfile::ALL
            .into_iter()
            .find(|profile| profile.options() == *self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
    use bevy::anti_alias::smaa::Smaa;
    use bevy::anti_alias::taa::TemporalAntiAliasing;
    use bevy::core_pipeline::prepass::{
        DepthPrepass, MotionVectorPrepass, NoBackgroundMotionVectors,
    };
    use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
    use bevy::light::{CascadeShadowConfig, DirectionalLightShadowMap};
    use bevy::post_process::bloom::Bloom;
    use bevy::render::camera::TemporalJitter;
    use bevy::render::view::ColorGrading;

    use crate::material::WaterFeatures;
    use crate::{CameraEnvironment, LightShafts, WaterCaustics};

    /// `profile`'s options at native resolution, where the world camera sharpens itself.
    fn native(profile: ShaderProfile) -> ShaderOptions {
        let mut options = profile.options();
        options.post.render_scale = 1.0;
        options
    }

    /// An app that applies shader options the way the render plugin does, starting from
    /// `options` when given.
    fn options_app(options: Option<ShaderOptions>) -> App {
        let mut app = App::new();
        app.insert_resource(DirectionalLightShadowMap { size: 512 })
            .init_resource::<Time>()
            .init_resource::<Assets<crate::VoxelMaterial>>()
            .add_plugins(ShaderOptionsPlugin);
        if let Some(options) = options {
            app.insert_resource(options);
        }
        app
    }

    /// A world camera with the components `Camera3d` would require in a full app.
    fn spawn_camera(app: &mut App) -> Entity {
        app.world_mut()
            .spawn((
                Msaa::Sample4,
                Tonemapping::None,
                ColorGrading::default(),
                CameraEnvironment::default(),
            ))
            .id()
    }

    /// Switches the live options to `anti_aliasing` and runs a frame.
    fn switch(app: &mut App, anti_aliasing: AntiAliasing) {
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .post
            .anti_aliasing = anti_aliasing;
        app.update();
    }

    /// The fog layers follow the presets; light shafts replace the sun glow.
    #[test]
    fn fog_layers_follow_presets() {
        let layers = |profile: ShaderProfile| profile.options().features().fog;
        let low = layers(ShaderProfile::Low);
        assert!(!low.cave && !low.mist && !low.sun_glow);
        let medium = layers(ShaderProfile::Medium);
        assert!(medium.cave && medium.mist && medium.sun_glow);
        let high = layers(ShaderProfile::High);
        assert!(high.cave && high.mist && !high.sun_glow);
    }

    /// Colored and held light compile in only where the options turn them on.
    #[test]
    fn lighting_features_follow_the_options() {
        let mut options = ShaderProfile::Ultra.options();
        let features = options.features();
        assert!(
            features.colored_light && features.held_light && features.ambient
        );
        options.lighting.colored_light = ColoredLight::Off;
        options.lighting.held_light = false;
        options.lighting.ambient = false;
        let features = options.features();
        assert!(
            !features.colored_light
                && !features.held_light
                && !features.ambient
        );
        assert!(!ShaderProfile::Low.options().features().colored_light);
    }

    /// A world camera rendering below native resolution leaves sharpening to the camera that
    /// scales its frame up.
    #[test]
    fn scaled_world_cameras_leave_sharpening_to_the_present_camera() {
        let mut app = options_app(Some(native(ShaderProfile::High)));
        let camera = spawn_camera(&mut app);
        app.update();
        let sharpened = |app: &App| {
            app.world()
                .get::<ContrastAdaptiveSharpening>(camera)
                .is_some()
        };
        assert!(sharpened(&app));
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .post
            .render_scale = 0.75;
        app.update();
        assert!(!sharpened(&app));
    }

    /// The light shaft quality puts its step count on the camera, removes it when off, and
    /// leaves it untouched while the options stay the same.
    #[test]
    fn shafts_follow_the_option() {
        let mut app = options_app(Some(ShaderProfile::High.options()));
        let camera = spawn_camera(&mut app);
        app.update();
        let shafts =
            |app: &App| app.world().get::<LightShafts>(camera).copied();
        assert_eq!(shafts(&app), Some(LightShafts { steps: 8 }));
        let set = |app: &mut App, quality| {
            app.world_mut()
                .resource_mut::<ShaderOptions>()
                .atmosphere
                .light_shafts = quality;
            app.update();
        };
        set(&mut app, ShaftQuality::Off);
        assert_eq!(shafts(&app), None);
        set(&mut app, ShaftQuality::High);
        assert_eq!(shafts(&app), Some(LightShafts { steps: 16 }));
        let changed = |app: &App| {
            app.world()
                .entity(camera)
                .get_ref::<LightShafts>()
                .unwrap()
                .last_changed()
        };
        let before = changed(&app);
        app.update();
        app.update();
        assert_eq!(changed(&app), before);
    }

    /// Caustics and screen-space reflections are drawn by the water optics path, so they
    /// compile in only with it.
    #[test]
    fn water_features_need_detail() {
        let mut options = ShaderProfile::Ultra.options();
        options.water.detail = false;
        assert_eq!(
            options.features().water,
            WaterFeatures {
                caustics: false,
                ssr_steps: 0
            }
        );
        options.water.detail = true;
        assert_eq!(
            options.features().water,
            WaterFeatures {
                caustics: true,
                ssr_steps: WaterReflections::High.steps()
            }
        );
    }

    /// The water options put the scene color copy and caustics on the camera, take them away
    /// when off, and leave them untouched while the options stay the same.
    #[test]
    fn water_options_follow_presets_and_toggles() {
        let mut app = options_app(Some(ShaderProfile::Low.options()));
        let camera = spawn_camera(&mut app);
        app.update();
        let state = |app: &App| {
            (
                app.world()
                    .get::<ScreenSpaceTransmission>(camera)
                    .map(|t| t.steps),
                app.world().get::<WaterCaustics>(camera).is_some(),
            )
        };
        assert_eq!(state(&app), (None, false));
        *app.world_mut().resource_mut::<ShaderOptions>() =
            ShaderProfile::Medium.options();
        app.update();
        assert_eq!(state(&app), (Some(1), true));
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .water
            .caustics = false;
        app.update();
        assert_eq!(state(&app), (Some(1), false));
        let changed = |app: &App| {
            app.world()
                .entity(camera)
                .get_ref::<ScreenSpaceTransmission>()
                .unwrap()
                .last_changed()
        };
        let before = changed(&app);
        app.update();
        app.update();
        assert_eq!(changed(&app), before);
        *app.world_mut().resource_mut::<ShaderOptions>() =
            ShaderProfile::Low.options();
        app.update();
        assert_eq!(state(&app), (None, false));
    }

    /// Each anti-aliasing mode leaves exactly its own components on the camera, and returning
    /// to TAA starts a fresh history.
    #[test]
    fn anti_aliasing_switches_leave_exactly_the_needed_components() {
        let mut app = options_app(Some(ShaderProfile::Low.options()));
        let camera = spawn_camera(&mut app);
        app.update();
        for (mode, msaa, smaa, taa) in [
            (AntiAliasing::Off, Msaa::Off, false, false),
            (AntiAliasing::Smaa, Msaa::Off, true, false),
            (AntiAliasing::Msaa4, Msaa::Sample4, false, false),
            (AntiAliasing::Taa, Msaa::Off, false, true),
            (AntiAliasing::Off, Msaa::Off, false, false),
            (AntiAliasing::Taa, Msaa::Off, false, true),
        ] {
            switch(&mut app, mode);
            let entity = app.world().entity(camera);
            assert_eq!(entity.get::<Msaa>(), Some(&msaa), "{mode:?}");
            assert_eq!(entity.contains::<Smaa>(), smaa, "{mode:?}");
            for present in [
                entity.contains::<TemporalAntiAliasing>(),
                entity.contains::<MotionVectorPrepass>(),
                entity.contains::<TemporalJitter>(),
                entity.contains::<NoBackgroundMotionVectors>(),
            ] {
                assert_eq!(present, taa, "{mode:?}");
            }
            assert!(entity.contains::<DepthPrepass>(), "{mode:?}");
        }
        let taa = app.world().get::<TemporalAntiAliasing>(camera).unwrap();
        assert!(taa.reset);
    }

    /// Frames without option changes leave the camera's components untouched.
    #[test]
    fn unchanged_options_do_not_touch_camera_components() {
        let mut app = options_app(Some(ShaderProfile::Medium.options()));
        let camera = spawn_camera(&mut app);
        app.update();
        let ticks = |app: &App| {
            let entity = app.world().entity(camera);
            (
                entity.get_ref::<Tonemapping>().unwrap().last_changed(),
                entity.get_ref::<ColorGrading>().unwrap().last_changed(),
                entity.get_ref::<Msaa>().unwrap().last_changed(),
            )
        };
        let before = ticks(&app);
        app.update();
        app.update();
        assert_eq!(ticks(&app), before);
    }

    /// Full bloom is twice Bevy's natural bloom, and zero bloom or sharpening removes its pass.
    #[test]
    fn bloom_and_sharpening_at_zero_remove_their_components() {
        // At native resolution the world camera itself sharpens.
        let mut app = options_app(Some(native(ShaderProfile::High)));
        let camera = spawn_camera(&mut app);
        app.update();
        {
            let mut options = app.world_mut().resource_mut::<ShaderOptions>();
            options.post.bloom = 1.0;
            options.post.sharpening = 0.6;
        }
        app.update();
        let entity = app.world().entity(camera);
        let bloom = entity.get::<Bloom>().unwrap();
        assert!((bloom.intensity - 0.30).abs() < 1e-6);
        let sharpening = entity.get::<ContrastAdaptiveSharpening>().unwrap();
        assert!((sharpening.sharpening_strength - 0.6).abs() < 1e-6);
        {
            let mut options = app.world_mut().resource_mut::<ShaderOptions>();
            options.post.bloom = 0.0;
            options.post.sharpening = 0.0;
        }
        app.update();
        let entity = app.world().entity(camera);
        assert!(!entity.contains::<Bloom>());
        assert!(!entity.contains::<ContrastAdaptiveSharpening>());
    }

    /// The shadow atlas and the sun's cascades follow the live preset.
    #[test]
    fn shadow_options_size_the_map_and_cascades() {
        let mut app = options_app(Some(ShaderProfile::Ultra.options()));
        let sun = app.world_mut().spawn(DirectionalLight::default()).id();
        app.update();
        let cascades = |app: &App| {
            app.world()
                .get::<CascadeShadowConfig>(sun)
                .unwrap()
                .bounds
                .len()
        };
        assert_eq!(
            app.world().resource::<DirectionalLightShadowMap>().size,
            2048
        );
        assert_eq!(cascades(&app), 4);
        *app.world_mut().resource_mut::<ShaderOptions>() =
            ShaderProfile::Low.options();
        app.update();
        assert_eq!(
            app.world().resource::<DirectionalLightShadowMap>().size,
            1024
        );
        assert_eq!(cascades(&app), 2);
    }

    /// Screen-space occlusion follows the option onto the cameras and off them again.
    #[test]
    fn occlusion_follows_the_option() {
        use crate::ScreenSpaceOcclusion;
        let mut app = options_app(Some(ShaderProfile::Ultra.options()));
        let camera = spawn_camera(&mut app);
        app.update();
        let occlusion = |app: &App| {
            app.world().get::<ScreenSpaceOcclusion>(camera).copied()
        };
        assert_eq!(
            occlusion(&app),
            Some(ScreenSpaceOcclusion(Occlusion::High))
        );
        *app.world_mut().resource_mut::<ShaderOptions>() =
            ShaderProfile::Low.options();
        app.update();
        assert_eq!(occlusion(&app), None);
    }

    /// Soft shadows take Bevy's PCSS path, chosen per light for every view, only while every
    /// world camera runs TAA, whose temporal filter hides its noise; otherwise, and with
    /// soft shadows off, the sun keeps hard shadows and the cameras Gaussian filtering.
    #[test]
    fn soft_shadows_need_taa() {
        use bevy::light::ShadowFilteringMethod;
        let mut app = options_app(Some(ShaderProfile::Ultra.options()));
        let camera = spawn_camera(&mut app);
        let sun = app.world_mut().spawn(DirectionalLight::default()).id();
        app.update();
        let state = |app: &App| {
            (
                app.world()
                    .get::<DirectionalLight>(sun)
                    .unwrap()
                    .soft_shadow_size,
                app.world().get::<ShadowFilteringMethod>(camera).copied(),
            )
        };
        assert_eq!(
            state(&app),
            (Some(20.0), Some(ShadowFilteringMethod::Temporal))
        );
        switch(&mut app, AntiAliasing::Msaa4);
        assert_eq!(state(&app), (None, Some(ShadowFilteringMethod::Gaussian)));
        switch(&mut app, AntiAliasing::Taa);
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .shadows
            .soft_shadows = SoftShadows::Off;
        app.update();
        assert_eq!(state(&app), (None, Some(ShadowFilteringMethod::Gaussian)));
    }

    /// Cameras and suns spawned after the options settle take them in the frame they spawn,
    /// before it is extracted, so no frame renders with the wrong components.
    #[test]
    fn cameras_and_suns_receive_options_on_spawn() {
        let mut app = options_app(Some(ShaderProfile::Ultra.options()));
        app.update();
        // Spawned during `Update`, as the game spawns its player and sun.
        app.add_systems(Update, |mut commands: Commands<'_, '_>| {
            commands.spawn((
                Msaa::Sample4,
                Tonemapping::None,
                ColorGrading::default(),
                CameraEnvironment::default(),
            ));
            commands.spawn(DirectionalLight::default());
        });
        app.update();
        let world = app.world_mut();
        let camera = world
            .query_filtered::<Entity, With<CameraEnvironment>>()
            .single(world)
            .unwrap();
        let sun = world
            .query_filtered::<Entity, With<DirectionalLight>>()
            .single(world)
            .unwrap();
        let world = app.world();
        assert!(world.entity(camera).contains::<TemporalAntiAliasing>());
        assert_eq!(world.get::<Msaa>(camera), Some(&Msaa::Off));
        assert_eq!(
            world.get::<CascadeShadowConfig>(sun).unwrap().bounds.len(),
            4
        );
    }

    /// Scenes that never chose options keep the camera they built.
    #[test]
    fn missing_options_leave_cameras_alone() {
        let mut app = options_app(None);
        let camera = spawn_camera(&mut app);
        app.update();
        app.update();
        let entity = app.world().entity(camera);
        assert_eq!(entity.get::<Msaa>(), Some(&Msaa::Sample4));
        assert_eq!(entity.get::<Tonemapping>(), Some(&Tonemapping::None));
        assert!(!entity.contains::<TemporalAntiAliasing>());
    }

    /// A camera switched on during `Update`, as the camera toggle does, starts its fresh TAA
    /// history in the same frame, whichever order the update systems run in.
    #[test]
    fn cameras_switched_during_update_reset_history_that_frame() {
        let mut app = App::new();
        app.add_plugins(ShaderOptionsPlugin);
        let camera = app
            .world_mut()
            .spawn((
                Camera {
                    is_active: false,
                    ..default()
                },
                TemporalAntiAliasing::default(),
            ))
            .id();
        app.update();
        app.world_mut()
            .get_mut::<TemporalAntiAliasing>(camera)
            .unwrap()
            .reset = false;
        app.add_systems(
            Update,
            move |mut cameras: Query<'_, '_, &mut Camera>| {
                if let Ok(mut c) = cameras.get_mut(camera) {
                    c.is_active = true;
                }
            },
        );
        app.update();
        assert!(
            app.world()
                .get::<TemporalAntiAliasing>(camera)
                .unwrap()
                .reset
        );
    }

    /// Voxel materials compile emission and exposure-relative light only where the options
    /// use them, so the low preset pays for neither.
    #[test]
    fn materials_follow_the_lighting_features() {
        use crate::{VoxelExt, VoxelMaterial};
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<Assets<VoxelMaterial>>()
            .insert_resource(ShaderProfile::Low.options())
            .add_plugins(ShaderOptionsPlugin);
        let material = |extension: VoxelExt| VoxelMaterial {
            base: StandardMaterial::default(),
            extension,
        };
        let ext = || {
            VoxelExt::builder()
                .array(Handle::default())
                // Single-page packs reuse the same handle.
                .extra_array(Handle::default())
                .animations(Handle::default())
                .water(Handle::default())
                .paints(Handle::default())
                .biome(Handle::default())
                .build()
        };
        let solid = app
            .world_mut()
            .resource_mut::<Assets<VoxelMaterial>>()
            .add(material(ext()));
        app.insert_resource(
            VoxelMaterials::builder()
                .solid(solid.clone())
                .cutout(solid.clone())
                .plants(solid.clone())
                .translucent(solid.clone())
                .build(),
        );
        let features = |app: &App| {
            app.world()
                .resource::<Assets<VoxelMaterial>>()
                .get(&solid)
                .unwrap()
                .extension
                .features
        };
        // New materials start with every feature, as standalone scenes need.
        assert!(ext().features.emission && ext().features.exposure);
        app.update();
        assert!(!features(&app).emission && !features(&app).exposure);
        // Compensation alone needs exposure-relative light.
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .post
            .exposure_compensation = 0.5;
        app.update();
        assert!(!features(&app).emission && features(&app).exposure);
        *app.world_mut().resource_mut::<ShaderOptions>() =
            ShaderProfile::Medium.options();
        app.update();
        assert!(features(&app).emission && features(&app).exposure);
    }

    /// The classic flag stays out of the settings file: only the shaders switch, never a
    /// hand-edited option, turns classic rendering on.
    #[test]
    fn classic_stays_out_of_the_settings_file() {
        use bevy::reflect::PartialReflect;
        use bevy::reflect::structs::Struct;
        let mut options = ShaderOptions::classic();
        assert!(options.field("classic").is_none());
        assert!(options.field("post").is_some());
        // Reflection, which loads settings, cannot turn it on either.
        options.apply(&ShaderProfile::Low.options());
        assert!(options.classic);
    }

    /// Classic options turn every effect off and compile only the classic shader path.
    #[test]
    fn classic_options_turn_every_effect_off() {
        let options = ShaderOptions::classic();
        assert!(options.classic);
        let features = options.features();
        assert!(features.classic);
        assert!(
            !features.emission && !features.ambient && !features.held_light
        );
        assert!(!features.colored_light && !features.exposure);
        assert!(
            !features.fog.cave && !features.fog.mist && !features.fog.sun_glow
        );
        assert!(!features.water.caustics && features.water.ssr_steps == 0);
        assert_eq!(options.post.anti_aliasing, AntiAliasing::Off);
        assert!((options.post.render_scale - 1.0).abs() < 1e-6);
        assert!(options.post.bloom == 0.0 && options.post.sharpening == 0.0);
        assert!(!options.post.eye_adaptation);
        assert_eq!(options.lighting.occlusion, Occlusion::Off);
        assert_eq!(options.atmosphere.light_shafts, ShaftQuality::Off);
        assert!(!options.water.detail && !options.water.caustics);
        assert!(ShaderProfile::ALL.iter().all(|p| !p.options().classic));
    }

    /// Classic cameras lose the atmosphere and tone mapping, and get both back with shaders
    /// on.
    #[test]
    fn classic_cameras_drop_the_sky_and_restore_it() {
        use bevy::light::AtmosphereEnvironmentMapLight;
        use bevy::pbr::AtmosphereSettings;
        let mut app = options_app(Some(ShaderOptions::classic()));
        let camera = spawn_camera(&mut app);
        app.world_mut()
            .entity_mut(camera)
            .insert(CameraEnvironment::sky_bundle());
        app.update();
        let entity = app.world().entity(camera);
        assert!(entity.contains::<ClassicView>());
        assert!(!entity.contains::<AtmosphereSettings>());
        assert!(!entity.contains::<AtmosphereEnvironmentMapLight>());
        assert_eq!(entity.get::<Tonemapping>(), Some(&Tonemapping::None));
        assert_eq!(entity.get::<DebandDither>(), Some(&DebandDither::Disabled));
        *app.world_mut().resource_mut::<ShaderOptions>() =
            ShaderProfile::High.options();
        app.update();
        let entity = app.world().entity(camera);
        assert!(!entity.contains::<ClassicView>());
        assert!(entity.contains::<AtmosphereSettings>());
        assert!(entity.contains::<AtmosphereEnvironmentMapLight>());
        assert_eq!(entity.get::<Tonemapping>(), Some(&Tonemapping::AcesFitted));
        assert_eq!(entity.get::<DebandDither>(), Some(&DebandDither::Enabled));
    }

    /// The classic sun casts no shadows, whatever the options were before.
    #[test]
    fn classic_suns_cast_no_shadows() {
        let mut app = options_app(Some(ShaderOptions::classic()));
        let sun = app
            .world_mut()
            .spawn(DirectionalLight {
                shadow_maps_enabled: true,
                ..default()
            })
            .id();
        app.update();
        let light = app.world().get::<DirectionalLight>(sun).unwrap();
        assert!(!light.shadow_maps_enabled);
    }

    /// Out-of-range values come back inside their domain and NaN takes the default.
    #[test]
    fn repair_clamps_and_replaces_nan() {
        let mut options = ShaderProfile::Low.options();
        assert!(!options.repair());
        assert_eq!(options, ShaderProfile::Low.options());
        options.post.bloom = 3.0;
        options.post.saturation = f32::NAN;
        assert!(options.repair());
        assert!((options.post.bloom - 1.0).abs() < 1e-6);
        assert!((options.post.saturation - 1.0).abs() < 1e-6);
    }
}
