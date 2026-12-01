//! Per-view water pass. Terrain pipelines are independent of the camera medium.

use bevy::app::SubApp;
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    binding_types::{
        storage_buffer_read_only_sized, texture_depth_2d,
        texture_depth_2d_multisampled, uniform_buffer,
    },
    *,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::storage::GpuShaderBuffer;
use bevy::render::view::{
    ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniformOffset,
    ViewUniforms,
};
use bevy::render::{Render, RenderStartup, RenderSystems};
use bevy::render::{camera::ExtractedCamera, diagnostic::RecordDiagnostics};
use bevy::shader::ShaderDefVal;

use super::{CameraEnvironment, scene::WaterScene};

/// Color format and depth sample count select the pipeline independently of submersion.
#[derive(Resource)]
pub(super) struct WaterPipeline {
    shader: Handle<Shader>,
    single: BindGroupLayoutDescriptor,
    multisampled: BindGroupLayoutDescriptor,
}

impl WaterPipeline {
    /// Registers startup and per-view preparation even for cameras currently in air.
    pub(super) fn register(render: &mut SubApp) {
        render
            .init_resource::<SpecializedRenderPipelines<Self>>()
            .add_systems(RenderStartup, Self::initialize)
            .add_systems(
                Render,
                WaterBindings::prepare.in_set(RenderSystems::PrepareBindGroups),
            );
    }

    /// Builds both depth binding layouts; actual view formats are specialized on demand.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
    ) {
        let layout = |depth| {
            BindGroupLayoutDescriptor::new(
                "water volume view",
                &BindGroupLayoutEntries::sequential(
                    ShaderStages::VERTEX_FRAGMENT,
                    (
                        uniform_buffer::<ViewUniform>(true),
                        depth,
                        storage_buffer_read_only_sized(false, None),
                    ),
                ),
            )
        };
        commands.insert_resource(Self {
            shader: assets.load("shaders/water_volume.wesl"),
            single: layout(texture_depth_2d()),
            multisampled: layout(texture_depth_2d_multisampled()),
        });
    }

    /// Chooses the binding type matching the camera's resolved or multisampled depth.
    fn layout(&self, msaa: Msaa) -> &BindGroupLayoutDescriptor {
        if msaa == Msaa::Off {
            &self.single
        } else {
            &self.multisampled
        }
    }

    /// Blends only water in front of the first opaque surface into the existing scene color.
    pub(super) fn draw(
        view: ViewQuery<'_, '_, WaterView<'static>>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (Some(env), Some(bindings), target, offset, camera, resolution) =
            view.into_inner()
        else {
            return;
        };
        if !env.underwater {
            return;
        }
        let Some(pipeline) = cache.get_render_pipeline(bindings.pipeline)
        else {
            return;
        };
        let diagnostics = ctx.diagnostic_recorder();
        let diagnostics = diagnostics.as_deref();
        let mut pass =
            ctx.command_encoder()
                .begin_render_pass(&RenderPassDescriptor {
                    label: Some("underwater attenuation"),
                    color_attachments: &[Some(target.get_color_attachment())],
                    ..default()
                });
        let span = diagnostics.pass_span(&mut pass, "underwater_attenuation");
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bindings.group, &[offset.offset]);
        if let Some(viewport) = Viewport::from_viewport_and_override(
            camera.viewport.as_ref(),
            resolution,
        ) {
            pass.set_viewport(
                viewport.physical_position.x as f32,
                viewport.physical_position.y as f32,
                viewport.physical_size.x as f32,
                viewport.physical_size.y as f32,
                viewport.depth.start,
                viewport.depth.end,
            );
        }
        pass.draw(0..3, 0..1);
        span.end(&mut pass);
    }
}

impl SpecializedRenderPipeline for WaterPipeline {
    type Key = (TextureFormat, Msaa);

    /// Integrates the visible water ray once per sample and preserves the target alpha channel.
    fn specialize(
        &self,
        (format, msaa): Self::Key,
    ) -> RenderPipelineDescriptor {
        let mut shader_defs = vec![
            ShaderDefVal::UInt("MATERIAL_BIND_GROUP".into(), 0),
            ShaderDefVal::UInt("WATER_SCENE_BINDING".into(), 2),
        ];
        if msaa != Msaa::Off {
            shader_defs.push("MULTISAMPLED".into());
        }
        RenderPipelineDescriptor {
            label: Some("water volume".into()),
            layout: vec![self.layout(msaa).clone()],
            vertex: VertexState {
                shader: self.shader.clone(),
                shader_defs: shader_defs.clone(),
                ..default()
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..default()
            },
            multisample: MultisampleState {
                count: msaa.samples(),
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs,
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::COLOR,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

/// All views use the same volume geometry; bindings follow the lifetime of the depth target.
type WaterView<'a> = (
    Option<&'a CameraEnvironment>,
    Option<&'a WaterBindings>,
    &'a ViewTarget,
    &'a ViewUniformOffset,
    &'a ExtractedCamera,
    Option<&'a MainPassResolutionOverride>,
);

/// Caches a view's GPU bindings across frames and across waterline crossings.
#[derive(Component)]
pub(super) struct WaterBindings {
    sources: (TextureViewId, BufferId, BufferId),
    pipeline: CachedRenderPipelineId,
    group: BindGroup,
}

/// Render resources used together to prepare the bindings for world cameras.
#[derive(SystemParam)]
struct WaterResources<'w> {
    device: Res<'w, RenderDevice>,
    cache: Res<'w, PipelineCache>,
    variants: ResMut<'w, SpecializedRenderPipelines<WaterPipeline>>,
    uniforms: Res<'w, ViewUniforms>,
    pipeline: Res<'w, WaterPipeline>,
    scene: Option<Res<'w, WaterScene>>,
    buffers: Res<'w, RenderAssets<GpuShaderBuffer>>,
}

type ViewInputs<'a> = (
    Entity,
    &'a ViewTarget,
    &'a ViewDepthStencilTexture,
    &'a Msaa,
    Option<&'a WaterBindings>,
);

impl WaterBindings {
    /// Warms the pass in air and rebuilds the bind group only when a GPU resource changes.
    fn prepare(
        mut commands: Commands<'_, '_>,
        mut gpu: WaterResources<'_>,
        views: Query<'_, '_, ViewInputs<'_>, With<CameraEnvironment>>,
    ) {
        let Some(buffer) = gpu.uniforms.uniforms.buffer() else {
            return;
        };
        let Some(scene) =
            gpu.scene.as_deref().and_then(|s| gpu.buffers.get(&s.0))
        else {
            return;
        };
        let scene = scene.buffer.clone();
        for (entity, target, depth, msaa, previous) in &views {
            let Some(depth) =
                depth.attachment.depth_stencil_views().depth_only_view()
            else {
                continue;
            };
            let sources = (depth.id(), buffer.id(), scene.id());
            let pipeline = gpu.variants.specialize(
                &gpu.cache,
                &gpu.pipeline,
                (target.main_texture_format(), *msaa),
            );
            if previous
                .is_some_and(|b| b.sources == sources && b.pipeline == pipeline)
            {
                continue;
            }
            let group = gpu.device.create_bind_group(
                "water volume view",
                &gpu.cache.get_bind_group_layout(gpu.pipeline.layout(*msaa)),
                &BindGroupEntries::sequential((
                    &gpu.uniforms.uniforms,
                    depth,
                    scene.as_entire_binding(),
                )),
            );
            commands.entity(entity).insert(Self {
                sources,
                pipeline,
                group,
            });
        }
    }
}
