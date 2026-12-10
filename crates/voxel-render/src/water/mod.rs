//! Integrates light through streamed water volumes after the scene depth and color are available.

mod caustics;
mod pass;
mod pipeline;
pub(crate) mod scene;
mod transparency;
mod tree;

use std::sync::Arc;

use bevy::core_pipeline::{prepass::ViewPrepassTextures, schedule::Core3d};
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_resource::TextureUsages;
use bevy::render::renderer::{RenderContext, ViewQuery};
use bevy::render::view::ViewDepthStencilTexture;
use caustics::CausticsPipeline;
pub use caustics::WaterCaustics;
use pipeline::WaterPipeline;
pub use pipeline::{WaterGpu, WaterPixelEstimates, WaterSceneBindings};
use scene::WaterScene;
use voxel_mesh::WaterVolume;

use crate::CameraEnvironment;

/// The tileable ripple normal map: RG = 0.5 + 0.5·n.xz of an upward normal, B = height. Its
/// `.meta` file makes every load, including the content pack's folder load, linear with a
/// repeating, linearly filtered sampler.
#[derive(Clone, Debug, ExtractResource, Resource)]
#[extract_app(RenderApp)]
pub(crate) struct WaterNormals(pub(crate) Handle<Image>);

impl WaterNormals {
    /// Asset path of the map, which `tools/texgen` generates.
    pub(crate) const PATH: &str =
        "content/assets/horizon/textures/environment/water_normal.png";
}

/// A chunk's disjoint world-space water boxes. Replaced together with its visual mesh.
#[derive(Clone, Component, Debug)]
pub struct WaterRegion(Arc<[WaterVolume]>);

impl From<Vec<WaterVolume>> for WaterRegion {
    /// Shares the mesher's lit optical volumes with the scene hierarchy.
    fn from(boxes: Vec<WaterVolume>) -> Self {
        Self(boxes.into())
    }
}

impl From<Vec<voxel_block::Aabb>> for WaterRegion {
    /// Preserves daylight for external callers supplying geometry alone.
    fn from(boxes: Vec<voxel_block::Aabb>) -> Self {
        Self(boxes.into_iter().map(WaterVolume::from).collect())
    }
}

/// Installs the water pass and requests sampleable depth before camera targets are created.
pub(crate) struct WaterPlugin;

impl WaterPlugin {
    /// Enables depth sampling on world cameras, including newly replaced camera settings.
    fn enable_depth(
        mut cameras: Query<
            '_,
            '_,
            (Entity, &mut Camera3d),
            With<CameraEnvironment>,
        >,
    ) {
        let binding = TextureUsages::TEXTURE_BINDING.bits();
        for (entity, mut camera) in &mut cameras {
            // Only a missing usage should mark Camera3d as changed for extraction.
            if camera.depth_texture_usages.0 & binding == 0 {
                camera.depth_texture_usages.0 |= binding;
                tracing::debug!(
                    "enabled water depth sampling for camera {}",
                    entity
                );
            }
        }
    }

    /// Copies the opaque scene's depth into the view's depth prepass texture, where water
    /// surfaces, drawn in the transmissive or transparent pass, find the bed behind them,
    /// including opaque meshes that stay out of the prepass.
    fn copy_bed_depth(
        view: ViewQuery<
            '_,
            '_,
            (&ViewDepthStencilTexture, &ViewPrepassTextures),
        >,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (depth, prepass) = view.into_inner();
        let Some(bed) = &prepass.depth else {
            return;
        };
        let recorder = ctx.diagnostic_recorder();
        let encoder = ctx.command_encoder();
        let diagnostics = recorder.as_deref();
        let span = diagnostics.time_span(encoder, "bed_depth_copy");
        encoder.copy_texture_to_texture(
            depth.texture().as_image_copy(),
            bed.texture.texture.as_image_copy(),
            prepass.size,
        );
        span.end(encoder);
    }
}

impl Plugin for WaterPlugin {
    /// Extracts camera and chunk state and schedules water after the scene pass.
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractResourcePlugin::<WaterScene>::default(),
            ExtractResourcePlugin::<crate::BiomeMap>::default(),
            ExtractResourcePlugin::<crate::SkyLight>::default(),
            ExtractResourcePlugin::<WaterNormals>::default(),
            ExtractComponentPlugin::<WaterCaustics>::default(),
            ExtractComponentPlugin::<CameraEnvironment>::default(),
        ))
        .add_systems(PostUpdate, Self::enable_depth)
        .add_systems(
            Last,
            WaterScene::update.run_if(resource_exists::<WaterScene>),
        );
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            WaterPipeline::register(render);
            CausticsPipeline::register(render);
            transparency::WaterPassOrder::register(render);
            render.add_systems(
                Core3d,
                Self::copy_bed_depth
                    .in_set(crate::pipeline::ShaderStage::DeferredDepth),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Water cameras require sampleable depth however their components are assembled.
    #[test]
    fn depth_sampling_supports_both_component_orders() {
        let mut app = App::new();
        app.add_plugins(WaterPlugin);
        let camera_first = app.world_mut().spawn(Camera3d::default()).id();
        let environment_first =
            app.world_mut().spawn(CameraEnvironment::default()).id();
        let unrelated = app.world_mut().spawn(Camera3d::default()).id();
        app.update();

        app.world_mut()
            .entity_mut(camera_first)
            .insert(CameraEnvironment::default());
        app.world_mut()
            .entity_mut(environment_first)
            .insert(Camera3d::default());
        app.update();

        let usage = |id| {
            TextureUsages::from(
                app.world()
                    .get::<Camera3d>(id)
                    .unwrap()
                    .depth_texture_usages,
            )
        };
        let sampled =
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        assert_eq!(usage(camera_first), sampled);
        assert_eq!(usage(environment_first), sampled);
        assert_eq!(usage(unrelated), TextureUsages::RENDER_ATTACHMENT);
    }

    /// Replacing camera settings restores sampling and preserves authored usage flags.
    #[test]
    fn camera_replacement_restores_only_missing_depth_usage() {
        let mut app = App::new();
        app.add_plugins(WaterPlugin);
        let id = app
            .world_mut()
            .spawn((Camera3d::default(), CameraEnvironment::default()))
            .id();
        app.update();
        let camera = app.world().get::<Camera3d>(id).unwrap();
        assert!(
            TextureUsages::from(camera.depth_texture_usages)
                .contains(TextureUsages::TEXTURE_BINDING)
        );

        let authored =
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        app.world_mut().entity_mut(id).insert(Camera3d {
            depth_texture_usages: authored.into(),
            ..default()
        });
        app.update();

        let sampled = authored | TextureUsages::TEXTURE_BINDING;
        let camera = app.world().get::<Camera3d>(id).unwrap();
        assert_eq!(TextureUsages::from(camera.depth_texture_usages), sampled);

        // A camera that already supports sampling must keep its original change tick.
        app.world_mut().entity_mut(id).insert(Camera3d {
            depth_texture_usages: sampled.into(),
            ..default()
        });
        let last_changed = |app: &App| {
            app.world()
                .entity(id)
                .get_ref::<Camera3d>()
                .unwrap()
                .last_changed()
        };
        let authored_tick = last_changed(&app);
        app.update();
        app.update();
        assert_eq!(last_changed(&app), authored_tick);
    }

    /// The normal map holds directions, not colors, and tiles: it must load as linear data
    /// with a repeating sampler however it is loaded, so its `.meta` file carries both.
    #[test]
    fn water_normals_load_linear_and_repeating() {
        use bevy::image::{
            CompressedImageFormats, ImageAddressMode, ImageFilterMode,
            ImageLoader, ImagePlugin, ImageSampler,
        };
        use bevy::render::render_resource::TextureFormat;

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                    .into(),
                ..default()
            },
            ImagePlugin::default(),
        ));
        // The render plugin registers the image loader in the game; this app has no renderer.
        app.register_asset_loader(ImageLoader::new(
            CompressedImageFormats::empty(),
        ));
        let handle: Handle<Image> = app
            .world()
            .resource::<AssetServer>()
            .load(WaterNormals::PATH);
        let mut image = None;
        for _ in 0..1000 {
            app.update();
            image = app
                .world()
                .resource::<Assets<Image>>()
                .get(&handle)
                .cloned();
            if image.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let image = image.unwrap_or_else(|| {
            panic!(
                "the water normal map did not load: {:?}",
                app.world()
                    .resource::<AssetServer>()
                    .get_load_state(&handle)
            )
        });
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba8Unorm);
        let ImageSampler::Descriptor(sampler) = image.sampler else {
            panic!("expected an explicit sampler, got {:?}", image.sampler);
        };
        for mode in [
            sampler.address_mode_u,
            sampler.address_mode_v,
            sampler.address_mode_w,
        ] {
            assert_eq!(mode, ImageAddressMode::Repeat);
        }
        assert_eq!(sampler.mag_filter, ImageFilterMode::Linear);
        assert_eq!(sampler.min_filter, ImageFilterMode::Linear);
    }
}
