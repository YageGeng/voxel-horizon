//! The light shaft passes: a half-resolution march through the sun's cascaded shadow maps,
//! and a depth-aware upsample that adds the result to the view. Both bind Bevy's mesh view
//! bind group at group 0, as Bevy's own volumetric fog does, so the shaders reuse its
//! lights, shadow lookup, prepass depth and atmosphere.

use bevy::app::SubApp;
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::schedule::Core3d;
use bevy::ecs::system::SystemParam;
use bevy::pbr::{
    MeshPipelineViewLayoutKey, MeshPipelineViewLayouts, MeshViewBindGroup,
    ViewKeyCache,
};
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    storage_buffer_read_only_sized, texture_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
    BindGroupLayoutEntries, BindingResource, BlendComponent, BlendFactor,
    BlendOperation, BlendState, Buffer, BufferBinding, CachedRenderPipelineId,
    ColorTargetState, ColorWrites, DynamicUniformBuffer, Extent3d,
    FragmentState, LoadOp, Operations, PipelineCache,
    RenderPassColorAttachment, RenderPipelineDescriptor, ShaderStages,
    ShaderType, SpecializedRenderPipeline, SpecializedRenderPipelines, StoreOp,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
    TextureUsages,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderQueue, ViewQuery,
};
use bevy::render::storage::GpuShaderBuffer;
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderStartup, RenderSystems};
use bevy::shader::ShaderDefVal;
use typed_builder::TypedBuilder;

use super::LightShafts;
use crate::pipeline::{FullscreenPass, ShaderStage};
use crate::{CameraEnvironment, DayTime, FogBuffer};

/// The two passes' shaders and their own bind group layouts; group 0 is Bevy's mesh view
/// layout for the view's key.
#[derive(Resource, TypedBuilder)]
pub(crate) struct ShaftsPipeline {
    /// The half-resolution march.
    march: Handle<Shader>,
    /// The full-resolution upsample.
    upsample: Handle<Shader>,
    /// The fog buffer and the view's shaft settings.
    march_layout: BindGroupLayoutDescriptor,
    /// The half-resolution shafts.
    upsample_layout: BindGroupLayoutDescriptor,
    /// Bevy's mesh view layouts, one per view key, for group 0.
    view_layouts: MeshPipelineViewLayouts,
    /// The full-screen triangle both passes draw.
    fullscreen: FullscreenShader,
}

/// Which of the two passes a pipeline draws.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ShaftsPass {
    /// Half-resolution march into the view's shaft texture.
    March,
    /// Full-resolution upsample added to the view target.
    Upsample,
}

/// What selects a shaft pipeline: the view's mesh layout, the medium the eye is in, the pass
/// and the format it writes.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, TypedBuilder)]
pub(crate) struct ShaftsKey {
    /// The view's mesh view layout, bound at group 0.
    view: MeshPipelineViewLayoutKey,
    /// Whether the eye is under water, which marches the water's beams instead of the air's.
    underwater: bool,
    /// The pass the pipeline draws.
    pass: ShaftsPass,
    /// The format of the texture it writes.
    format: TextureFormat,
}

/// A view's shaft settings, as `light_shafts.wesl` declares them.
#[derive(Clone, Copy, ShaderType)]
struct ShaftsUniform {
    /// Shadow samples per ray.
    steps: u32,
    /// World height of the surface of the water around an underwater eye.
    water_surface: f32,
    /// Shaft strength for the sun's height, `DayTime::shaft_strength`.
    strength: f32,
}

/// Every view's [`ShaftsUniform`], written once per frame.
#[derive(Default, Resource)]
struct ShaftsUniforms(DynamicUniformBuffer<ShaftsUniform>);

/// A view's pipelines for this frame.
#[derive(Clone, Copy)]
struct ShaftsPipelines {
    march: CachedRenderPipelineId,
    upsample: CachedRenderPipelineId,
}

/// A view's bind groups for this frame.
struct ShaftsGroups {
    march: BindGroup,
    upsample: BindGroup,
}

/// A view's shaft resources for this frame: pipelines, the half-resolution texture and the
/// bind groups that read it.
#[derive(Component)]
pub(super) struct ViewShafts {
    pipelines: ShaftsPipelines,
    texture: CachedTexture,
    groups: ShaftsGroups,
}

/// What a view's shafts are prepared from.
type ShaftViews<'a> = (
    Entity,
    &'a ExtractedView,
    &'a ViewTarget,
    &'a LightShafts,
    &'a CameraEnvironment,
);

/// Render resources the per-view shaft resources are built from.
#[derive(SystemParam)]
struct ShaftResources<'w> {
    device: Res<'w, RenderDevice>,
    queue: Res<'w, RenderQueue>,
    cache: Res<'w, PipelineCache>,
    pipeline: Res<'w, ShaftsPipeline>,
    variants: ResMut<'w, SpecializedRenderPipelines<ShaftsPipeline>>,
    uniforms: ResMut<'w, ShaftsUniforms>,
    textures: ResMut<'w, TextureCache>,
    keys: Res<'w, ViewKeyCache>,
    fog: Option<Res<'w, FogBuffer>>,
    time: Option<Res<'w, DayTime>>,
    buffers: Res<'w, RenderAssets<GpuShaderBuffer>>,
}

impl ShaftsPipeline {
    /// Entry shader of the march.
    const MARCH_SHADER: &str = "shaders/light_shafts.wesl";
    /// Entry shader of the upsample.
    const UPSAMPLE_SHADER: &str = "shaders/light_shafts_upsample.wesl";
    /// Format of the half-resolution shafts: scattered light in RGB, view depth in alpha.
    const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

    /// Registers the pipeline, the per-view preparation and the pass.
    pub(crate) fn register(render: &mut SubApp) {
        render
            .init_resource::<SpecializedRenderPipelines<Self>>()
            .init_resource::<ShaftsUniforms>()
            // After Bevy builds the mesh view layouts the passes bind at group 0.
            .add_systems(
                RenderStartup,
                Self::initialize.after(bevy::pbr::MeshPipelineSystems),
            )
            .add_systems(
                Render,
                ViewShafts::prepare.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Core3d,
                ViewShafts::draw.in_set(ShaderStage::Composite),
            );
    }

    /// Loads the shaders and builds the passes' own layouts.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        view_layouts: Res<'_, MeshPipelineViewLayouts>,
        fullscreen: Res<'_, FullscreenShader>,
    ) {
        let march_layout = BindGroupLayoutDescriptor::new(
            "light shafts march",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    storage_buffer_read_only_sized(false, None),
                    uniform_buffer::<ShaftsUniform>(false),
                ),
            ),
        );
        // The upsample loads exact texels, weighting them itself.
        let upsample_layout = BindGroupLayoutDescriptor::new(
            "light shafts upsample",
            &BindGroupLayoutEntries::single(
                ShaderStages::FRAGMENT,
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        );
        commands.insert_resource(
            Self::builder()
                .march(assets.load(Self::MARCH_SHADER))
                .upsample(assets.load(Self::UPSAMPLE_SHADER))
                .march_layout(march_layout)
                .upsample_layout(upsample_layout)
                .view_layouts(view_layouts.clone())
                .fullscreen(fullscreen.clone())
                .build(),
        );
    }
}

impl SpecializedRenderPipeline for ShaftsPipeline {
    type Key = ShaftsKey;

    /// One pipeline per pass, view layout and medium. The march overwrites its texture; the
    /// upsample adds light to the view and keeps its alpha.
    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut shader_defs: Vec<ShaderDefVal> =
            vec!["SHADOW_FILTER_METHOD_HARDWARE_2X2".into()];
        for (flag, def) in [
            (MeshPipelineViewLayoutKey::MULTISAMPLED, "MULTISAMPLED"),
            (MeshPipelineViewLayoutKey::DEPTH_PREPASS, "DEPTH_PREPASS"),
            (MeshPipelineViewLayoutKey::ATMOSPHERE, "ATMOSPHERE"),
        ] {
            if key.view.contains(flag) {
                shader_defs.push(def.into());
            }
        }
        if key.underwater {
            shader_defs.push("UNDERWATER".into());
        }
        let (label, shader, layout, blend) = match key.pass {
            ShaftsPass::March => {
                ("light shafts march", &self.march, &self.march_layout, None)
            }
            ShaftsPass::Upsample => (
                "light shafts upsample",
                &self.upsample,
                &self.upsample_layout,
                Some(BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                }),
            ),
        };
        RenderPipelineDescriptor {
            label: Some(label.into()),
            layout: vec![
                self.view_layouts.get_view_layout(key.view).main_layout,
                layout.clone(),
            ],
            vertex: self.fullscreen.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: shader.clone(),
                shader_defs,
                targets: vec![Some(ColorTargetState {
                    format: key.format,
                    blend,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

impl ShaftResources<'_> {
    /// The fog buffer on the GPU, once the materials created it and it was uploaded.
    fn fog_buffer(&self) -> Option<Buffer> {
        let fog = self.fog.as_ref()?;
        Some(self.buffers.get(&fog.0)?.buffer.clone())
    }

    /// Writes every view's settings at `strength` and returns the buffer with each view's
    /// offset into it, in query order.
    fn write_uniforms(
        &mut self,
        views: &Query<'_, '_, ShaftViews<'_>>,
        strength: f32,
    ) -> Option<(Buffer, Vec<u32>)> {
        let offsets = {
            let mut writer = self.uniforms.0.get_writer(
                views.iter().len(),
                &self.device,
                &self.queue,
            )?;
            views
                .iter()
                .map(|(.., shafts, environment)| {
                    writer.write(&ShaftsUniform {
                        steps: shafts.steps,
                        water_surface: environment.water_surface,
                        strength,
                    })
                })
                .collect()
        };
        Some((self.uniforms.0.buffer()?.clone(), offsets))
    }

    /// The march and upsample pipelines of a view with mesh layout `view`, writing a target
    /// of `format`, with the eye under water or not.
    fn pipelines(
        &mut self,
        view: MeshPipelineViewLayoutKey,
        underwater: bool,
        format: TextureFormat,
    ) -> ShaftsPipelines {
        let mut specialize = |pass, format| {
            let key = ShaftsKey::builder()
                .view(view)
                .underwater(underwater)
                .pass(pass)
                .format(format)
                .build();
            self.variants.specialize(&self.cache, &self.pipeline, key)
        };
        ShaftsPipelines {
            march: specialize(ShaftsPass::March, ShaftsPipeline::FORMAT),
            upsample: specialize(ShaftsPass::Upsample, format),
        }
    }

    /// The half-resolution shaft texture of `size` from Bevy's texture cache, which keeps it
    /// across frames while views ask for it.
    fn texture(&mut self, size: UVec2) -> CachedTexture {
        self.textures.get(
            &self.device,
            TextureDescriptor {
                label: Some("light shafts"),
                size: Extent3d {
                    width: size.x.max(1),
                    height: size.y.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: ShaftsPipeline::FORMAT,
                usage: TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
    }

    /// Binds the fog and the view's settings at `offset` for the march, and its shaft
    /// `texture` for the upsample.
    fn groups(
        &self,
        fog: &Buffer,
        uniforms: &Buffer,
        offset: u32,
        texture: &CachedTexture,
    ) -> ShaftsGroups {
        let layout = |layout| self.cache.get_bind_group_layout(layout);
        ShaftsGroups {
            march: self.device.create_bind_group(
                "light shafts march",
                &layout(&self.pipeline.march_layout),
                &BindGroupEntries::sequential((
                    fog.as_entire_binding(),
                    BindingResource::Buffer(BufferBinding {
                        buffer: uniforms,
                        offset: u64::from(offset),
                        size: Some(ShaftsUniform::min_size()),
                    }),
                )),
            ),
            upsample: self.device.create_bind_group(
                "light shafts upsample",
                &layout(&self.pipeline.upsample_layout),
                &BindGroupEntries::single(&texture.default_view),
            ),
        }
    }
}

impl ViewShafts {
    /// Prepares every shaft view for this frame: writes its settings, specializes its
    /// pipelines, takes its half-resolution texture from the cache and binds both passes.
    /// Views whose shafts were turned off, and every view while the sun is down, lose last
    /// frame's resources, so the passes do not run.
    fn prepare(
        mut commands: Commands<'_, '_>,
        mut gpu: ShaftResources<'_>,
        views: Query<'_, '_, ShaftViews<'_>>,
        stale: Query<'_, '_, Entity, (With<Self>, Without<LightShafts>)>,
    ) {
        for entity in &stale {
            commands.entity(entity).remove::<Self>();
        }
        let strength =
            gpu.time.as_ref().map_or(1., |time| time.shaft_strength());
        let (Some(fog), true) = (gpu.fog_buffer(), strength > 0.) else {
            for (entity, ..) in &views {
                commands.entity(entity).remove::<Self>();
            }
            return;
        };
        let Some((uniforms, offsets)) = gpu.write_uniforms(&views, strength)
        else {
            return;
        };
        for ((entity, view, target, _, environment), offset) in
            views.iter().zip(offsets)
        {
            let Some(&mesh_key) = gpu.keys.get(&view.retained_view_entity)
            else {
                commands.entity(entity).remove::<Self>();
                continue;
            };
            let pipelines = gpu.pipelines(
                mesh_key.into(),
                environment.underwater,
                target.main_texture_format(),
            );
            let texture = gpu.texture((view.viewport.zw() + 1) / 2);
            let groups = gpu.groups(&fog, &uniforms, offset, &texture);
            commands.entity(entity).insert(Self {
                pipelines,
                texture,
                groups,
            });
        }
    }

    /// Marches the view's shafts into its half-resolution texture, then adds them to the view.
    fn draw(
        view: ViewQuery<
            '_,
            '_,
            (&ViewTarget, Option<&Self>, &MeshViewBindGroup),
        >,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (target, shafts, mesh_view) = view.into_inner();
        let Some(shafts) = shafts else {
            return;
        };
        let (Some(march), Some(upsample)) = (
            cache.get_render_pipeline(shafts.pipelines.march),
            cache.get_render_pipeline(shafts.pipelines.upsample),
        ) else {
            return;
        };
        let pass = |label| {
            FullscreenPass::builder()
                .label(label)
                .group(&mesh_view.main)
                .offsets(&mesh_view.main_offsets)
                .build()
        };
        let encoder = ctx.command_encoder();
        pass("light shafts march").encode(
            encoder,
            march,
            RenderPassColorAttachment {
                view: &shafts.texture.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(default()),
                    store: StoreOp::Store,
                },
            },
            Some(&shafts.groups.march),
        );
        // Bevy's unsampled attachment loads the resolved scene the shafts add to.
        pass("light shafts upsample").encode(
            encoder,
            upsample,
            target.get_unsampled_color_attachment(),
            Some(&shafts.groups.upsample),
        );
    }
}
