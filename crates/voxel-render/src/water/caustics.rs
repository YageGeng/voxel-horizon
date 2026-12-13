//! Caustics under water: the bright, rippling patterns sunlight focused by the water surface
//! casts on everything below it. A full-screen pass multiplies the opaque scene around an
//! underwater eye by `1 + caustics` before underwater attenuation dims it, binding Bevy's
//! mesh view bind group at group 0 like the light shafts, for the lights, shadow lookup,
//! prepass depth and atmosphere.

use bevy::app::SubApp;
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::FullscreenShader;
use bevy::ecs::system::SystemParam;
use bevy::pbr::{
    MeshPipelineViewLayoutKey, MeshPipelineViewLayouts, MeshViewBindGroup,
    ViewKeyCache,
};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::extract_component::ExtractComponent;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
    BindGroupLayoutEntries, BindingResource, BlendFactor, Buffer,
    BufferBinding, CachedRenderPipelineId, ColorTargetState, ColorWrites,
    DynamicUniformBuffer, FragmentState, MultisampleState, PipelineCache,
    RenderPipelineDescriptor, Sampler, SamplerBindingType, ShaderStages,
    ShaderType, SpecializedRenderPipeline, SpecializedRenderPipelines,
    TextureFormat, TextureSampleType, TextureView,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderQueue, ViewQuery,
};
use bevy::render::texture::GpuImage;
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use typed_builder::TypedBuilder;

use super::WaterNormals;
use crate::pipeline::FullscreenPass;
use crate::{CameraEnvironment, DayTimeVisuals, SkyFrame};

/// Draws caustics on the underwater scene of this world camera; shader options insert it
/// while water optics and caustics are on.
#[derive(
    Clone, Component, Copy, Debug, Default, Eq, ExtractComponent, PartialEq,
)]
#[extract_app(RenderApp)]
pub struct WaterCaustics;

/// The pass's shader and its own bind group layout; group 0 is Bevy's mesh view layout for
/// the view's key.
#[derive(Resource, TypedBuilder)]
pub(super) struct CausticsPipeline {
    /// The full-screen caustics shader.
    shader: Handle<Shader>,
    /// The ripple normal map, its sampler and the view's water surface height.
    layout: BindGroupLayoutDescriptor,
    /// Bevy's mesh view layouts, one per view key, for group 0.
    view_layouts: MeshPipelineViewLayouts,
    /// The full-screen triangle.
    fullscreen: FullscreenShader,
}

/// What selects a caustics pipeline: the view's mesh layout and the main pass's color
/// format and sample count, which the pass draws into.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct CausticsKey {
    view: MeshPipelineViewLayoutKey,
    format: TextureFormat,
    samples: u32,
}

/// A view's caustics settings, as `water_caustics_pass.wesl` declares them.
#[derive(Clone, Copy, ShaderType)]
struct CausticsUniform {
    /// World height of the surface of the water around the underwater eye.
    water_surface: f32,
}

/// Every view's [`CausticsUniform`], written once per frame.
#[derive(Default, Resource)]
struct CausticsUniforms(DynamicUniformBuffer<CausticsUniform>);

/// A view's caustics pipeline and bind group for this frame.
#[derive(Component)]
pub(super) struct ViewCaustics {
    pipeline: CachedRenderPipelineId,
    group: BindGroup,
}

/// What a view's caustics are prepared from.
type CausticViews<'a> = (
    Entity,
    &'a ExtractedView,
    &'a ViewTarget,
    &'a Msaa,
    &'a CameraEnvironment,
);

/// What a view's caustics pass reads: its prepared resources, target, mesh view bind group
/// and viewport.
type CausticPass<'a> = (
    Option<&'a ViewCaustics>,
    &'a ViewTarget,
    &'a MeshViewBindGroup,
    &'a ExtractedCamera,
    Option<&'a MainPassResolutionOverride>,
);

/// Render resources the per-view caustics resources are built from.
#[derive(SystemParam)]
struct CausticResources<'w> {
    device: Res<'w, RenderDevice>,
    queue: Res<'w, RenderQueue>,
    cache: Res<'w, PipelineCache>,
    pipeline: Res<'w, CausticsPipeline>,
    variants: ResMut<'w, SpecializedRenderPipelines<CausticsPipeline>>,
    uniforms: ResMut<'w, CausticsUniforms>,
    keys: Res<'w, ViewKeyCache>,
    normals: Option<Res<'w, WaterNormals>>,
    images: Res<'w, RenderAssets<GpuImage>>,
    // Render passes must follow the predicted sun even between server packets.
    time: Option<Res<'w, SkyFrame>>,
}

impl CausticsPipeline {
    /// Entry shader of the pass.
    const SHADER: &str = "shaders/water_caustics_pass.wesl";

    /// Registers the pipeline and the per-view preparation; `WaterPassOrder` schedules the
    /// pass itself, before underwater attenuation.
    pub(super) fn register(render: &mut SubApp) {
        render
            .init_resource::<SpecializedRenderPipelines<Self>>()
            .init_resource::<CausticsUniforms>()
            // After Bevy builds the mesh view layouts the pass binds at group 0.
            .add_systems(
                RenderStartup,
                Self::initialize.after(bevy::pbr::MeshPipelineSystems),
            )
            .add_systems(
                Render,
                ViewCaustics::prepare.in_set(RenderSystems::PrepareBindGroups),
            );
    }

    /// Loads the shader and builds the pass's own layout.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        view_layouts: Res<'_, MeshPipelineViewLayouts>,
        fullscreen: Res<'_, FullscreenShader>,
    ) {
        let layout = BindGroupLayoutDescriptor::new(
            "water caustics",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer::<CausticsUniform>(false),
                ),
            ),
        );
        commands.insert_resource(
            Self::builder()
                .shader(assets.load(Self::SHADER))
                .layout(layout)
                .view_layouts(view_layouts.clone())
                .fullscreen(fullscreen.clone())
                .build(),
        );
    }
}

impl SpecializedRenderPipeline for CausticsPipeline {
    type Key = CausticsKey;

    /// One pipeline per view layout, format and sample count. The pass multiplies the scene
    /// color by `1 + caustics` and keeps its alpha.
    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some("water caustics".into()),
            layout: vec![
                self.view_layouts.get_view_layout(key.view).main_layout,
                self.layout.clone(),
            ],
            vertex: self.fullscreen.to_vertex_state(),
            multisample: MultisampleState {
                count: key.samples,
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs: FullscreenPass::mesh_view_defs(key.view),
                targets: vec![Some(ColorTargetState {
                    format: key.format,
                    // scene + scene × caustics.
                    blend: Some(FullscreenPass::additive(BlendFactor::Dst)),
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

impl CausticResources<'_> {
    /// The ripple normal map's view and sampler, once the map is on the GPU.
    fn normal_map(&self) -> Option<(TextureView, Sampler)> {
        let image = self.images.get(&self.normals.as_ref()?.0)?;
        Some((image.texture_view.clone(), image.sampler.clone()))
    }

    /// Whether the sun is above the horizon; always, in scenes without a clock.
    fn sunlit(&self) -> bool {
        self.time
            .as_ref()
            .is_none_or(|time| time.shaft_strength() > 0.)
    }

    /// Writes the water surface of each of `views` and returns the buffer with each view's
    /// offset into it, in the views' order.
    fn write_uniforms<'a>(
        &mut self,
        views: impl Iterator<Item = CausticViews<'a>> + Clone,
    ) -> Option<(Buffer, Vec<u32>)> {
        let offsets = {
            let mut writer = self.uniforms.0.get_writer(
                views.clone().count(),
                &self.device,
                &self.queue,
            )?;
            views
                .map(|(.., environment)| {
                    writer.write(&CausticsUniform {
                        water_surface: environment.water_surface,
                    })
                })
                .collect()
        };
        Some((self.uniforms.0.buffer()?.clone(), offsets))
    }

    /// The caustics pipeline of `view`, drawing into `target` with `msaa`, once Bevy has
    /// keyed the view's mesh layout.
    fn pipeline(
        &mut self,
        view: &ExtractedView,
        target: &ViewTarget,
        msaa: Msaa,
    ) -> Option<CachedRenderPipelineId> {
        let mesh_key = *self.keys.get(&view.retained_view_entity)?;
        let key = CausticsKey {
            view: mesh_key.into(),
            format: target.main_texture_format(),
            samples: msaa.samples(),
        };
        Some(self.variants.specialize(&self.cache, &self.pipeline, key))
    }

    /// Binds the normal map `texture` with `map_sampler`, and the view's settings at
    /// `offset` into `uniforms`.
    fn group(
        &self,
        texture: &TextureView,
        map_sampler: &Sampler,
        uniforms: &Buffer,
        offset: u32,
    ) -> BindGroup {
        self.device.create_bind_group(
            "water caustics",
            &self.cache.get_bind_group_layout(&self.pipeline.layout),
            &BindGroupEntries::sequential((
                texture,
                map_sampler,
                BindingResource::Buffer(BufferBinding {
                    buffer: uniforms,
                    offset: u64::from(offset),
                    size: Some(CausticsUniform::min_size()),
                }),
            )),
        )
    }
}

impl ViewCaustics {
    /// Prepares caustics for every underwater view with [`WaterCaustics`]: writes its water
    /// surface, specializes its pipeline and binds the normal map. Other views, and every
    /// view while the sun is down or the normal map is not on the GPU yet, lose last frame's
    /// resources, so the pass does not run.
    fn prepare(
        mut commands: Commands<'_, '_>,
        mut gpu: CausticResources<'_>,
        views: Query<'_, '_, CausticViews<'_>, With<WaterCaustics>>,
        stale: Query<'_, '_, Entity, (With<Self>, Without<WaterCaustics>)>,
    ) {
        for entity in &stale {
            commands.entity(entity).remove::<Self>();
        }
        let normal_map = gpu.normal_map().filter(|_| gpu.sunlit());
        // Only an eye under water sees the scene the caustics light.
        for (entity, .., environment) in &views {
            if normal_map.is_none() || !environment.underwater {
                commands.entity(entity).remove::<Self>();
            }
        }
        let Some((texture, map_sampler)) = normal_map else {
            return;
        };
        let underwater = || {
            views
                .iter()
                .filter(|(.., environment)| environment.underwater)
        };
        let Some((uniforms, offsets)) = gpu.write_uniforms(underwater()) else {
            return;
        };
        for ((entity, view, target, msaa, _), offset) in
            underwater().zip(offsets)
        {
            let Some(pipeline) = gpu.pipeline(view, target, *msaa) else {
                continue;
            };
            let group = gpu.group(&texture, &map_sampler, &uniforms, offset);
            commands.entity(entity).insert(Self { pipeline, group });
        }
    }

    /// Multiplies the view's opaque scene by `1 + caustics`, into the main pass's color
    /// attachment, multisampled where the view is.
    // ponytail: every pixel takes the height of the water above the eye as its surface, a
    // limit shared with the underwater light shafts; looking into another body of water is
    // off by the difference. Find the surface per pixel if that shows in play.
    pub(super) fn draw(
        view: ViewQuery<'_, '_, CausticPass<'static>>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (caustics, target, mesh_view, camera, resolution) =
            view.into_inner();
        let Some(caustics) = caustics else {
            return;
        };
        let Some(pipeline) = cache.get_render_pipeline(caustics.pipeline)
        else {
            return;
        };
        let viewport = Viewport::from_viewport_and_override(
            camera.viewport.as_ref(),
            resolution,
        );
        let recorder = ctx.diagnostic_recorder();
        FullscreenPass::builder()
            .label("water caustics")
            .group(&mesh_view.main)
            .offsets(&mesh_view.main_offsets)
            .viewport(viewport.as_ref())
            .diagnostics(recorder.as_deref())
            .build()
            .encode(
                ctx.command_encoder(),
                pipeline,
                target.get_color_attachment(),
                Some(&caustics.group),
            );
    }
}
