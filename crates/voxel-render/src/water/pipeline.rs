//! Per-view water pass. Terrain pipelines are independent of the camera medium.

use bevy::app::SubApp;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    binding_types::{
        storage_buffer_read_only_sized, texture_2d, texture_depth_2d,
        texture_depth_2d_multisampled, uniform_buffer,
    },
    *,
};
use bevy::render::renderer::RenderDevice;
use bevy::render::storage::GpuShaderBuffer;
use bevy::render::texture::GpuImage;
use bevy::render::view::{
    ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniforms,
};
use bevy::render::{Render, RenderStartup, RenderSystems};
use bevy::shader::ShaderDefVal;

use super::{CameraEnvironment, scene::WaterScene};
use crate::{BiomeMap, SkyLight};

/// Color format and depth sample count select the pipeline independently of submersion.
#[derive(Resource)]
pub(super) struct WaterPipeline {
    shader: Handle<Shader>,
    depth_layouts: [BindGroupLayoutDescriptor; 2],
    overlay_layout: BindGroupLayoutDescriptor,
}

impl WaterPipeline {
    /// Registers startup and per-view preparation even for cameras currently in air.
    pub(super) fn register(render: &mut SubApp) {
        render
            .init_resource::<SpecializedRenderPipelines<Self>>()
            .add_observer(WaterBindings::release)
            .add_systems(RenderStartup, Self::initialize)
            .add_systems(
                Render,
                WaterBindings::prepare.in_set(RenderSystems::PrepareBindGroups),
            );
    }

    /// Builds both depth binding layouts; actual view formats are specialized on demand.
    /// The biome map takes the slots terrain materials give it, so both share its shader module.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
    ) {
        let layout = |depth| {
            BindGroupLayoutDescriptor::new(
                "water volume view",
                &BindGroupLayoutEntries::with_indices(
                    ShaderStages::VERTEX_FRAGMENT,
                    (
                        (0, uniform_buffer::<ViewUniform>(true)),
                        (1, depth),
                        (2, storage_buffer_read_only_sized(false, None)),
                        (
                            105,
                            texture_2d(TextureSampleType::Float {
                                filterable: true,
                            }),
                        ),
                        (
                            106,
                            texture_2d(TextureSampleType::Float {
                                filterable: true,
                            }),
                        ),
                        (111, storage_buffer_read_only_sized(false, None)),
                    ),
                ),
            )
        };
        commands.insert_resource(Self {
            shader: assets.load("shaders/water_volume.wesl"),
            depth_layouts: [
                layout(texture_depth_2d()),
                layout(texture_depth_2d_multisampled()),
            ],
            overlay_layout: BindGroupLayoutDescriptor::new(
                "water pixel estimate",
                &BindGroupLayoutEntries::single(
                    ShaderStages::FRAGMENT,
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
            ),
        });
    }

    /// Chooses the binding type matching the camera's resolved or multisampled depth.
    fn layout(&self, msaa: Msaa) -> &BindGroupLayoutDescriptor {
        let [single, multi] = &self.depth_layouts;
        if msaa == Msaa::Off { single } else { multi }
    }
}

impl SpecializedRenderPipeline for WaterPipeline {
    type Key = (TextureFormat, Msaa, WaterStage);

    /// Integrates the visible water ray once per sample and preserves the target alpha channel.
    fn specialize(
        &self,
        (format, msaa, stage): Self::Key,
    ) -> RenderPipelineDescriptor {
        let mut shader_defs = vec![
            ShaderDefVal::UInt("MATERIAL_BIND_GROUP".into(), 0),
            ShaderDefVal::UInt("WATER_SCENE_BINDING".into(), 2),
        ];
        if msaa != Msaa::Off {
            shader_defs.push("MULTISAMPLED".into());
        }
        let mut layout = vec![self.layout(msaa).clone()];
        let estimate = stage == WaterStage::Estimate;
        match stage {
            WaterStage::Estimate => shader_defs.push("ESTIMATE".into()),
            WaterStage::Resolve => {
                shader_defs.push("RESOLVE".into());
                layout.push(self.overlay_layout.clone());
            },
            WaterStage::Direct => {},
        }
        RenderPipelineDescriptor {
            label: Some("water volume".into()),
            layout,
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
                count: if estimate { 1 } else { msaa.samples() },
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs,
                entry_point: Some(if estimate {
                    "estimate".into()
                } else {
                    "fragment".into()
                }),
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: (!estimate)
                        .then_some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: if estimate {
                        ColorWrites::ALL
                    } else {
                        ColorWrites::COLOR
                    },
                })],
                ..default()
            }),
            ..default()
        }
    }
}

/// Four-sample views estimate at pixel frequency before compositing at sample frequency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum WaterStage {
    Direct,
    Estimate,
    Resolve,
}

/// Per-view intermediate shared by the estimation and resolve passes.
#[derive(Component)]
pub struct WaterPixelEstimates {
    view: TextureView,
    pub(super) group: BindGroup,
}

impl WaterPixelEstimates {
    const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

    /// Returns the resolved estimate texture for render-graph diagnostics after the water pass.
    pub fn view(&self) -> &TextureView {
        &self.view
    }

    /// Allocates one texel per main-pass pixel, including any viewport offset.
    fn new(gpu: &WaterResources<'_>, size: Extent3d) -> Self {
        let texture = gpu.device.create_texture(&TextureDescriptor {
            label: Some("water pixel estimates"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: Self::FORMAT,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        let group = gpu.device.create_bind_group(
            "water pixel estimate",
            &gpu.cache
                .get_bind_group_layout(&gpu.pipeline.overlay_layout),
            &BindGroupEntries::single(&view),
        );
        Self { view, group }
    }
}

/// Pipelines prepared for the view's format and sample count before its first submerged frame.
pub(super) struct WaterPipelines {
    pub(super) composite: CachedRenderPipelineId,
    pub(super) estimate: Option<CachedRenderPipelineId>,
}

/// Caches a view's GPU bindings across frames and across waterline crossings.
#[derive(Component)]
pub(super) struct WaterBindings {
    sources: (
        TextureViewId,
        BufferId,
        BufferId,
        BufferId,
        TextureViewId,
        TextureViewId,
    ),
    pub(super) pipelines: WaterPipelines,
    pub(super) group: BindGroup,
}

/// Render resources used together to prepare the bindings for world cameras.
#[derive(SystemParam)]
struct WaterResources<'w> {
    device: Res<'w, RenderDevice>,
    cache: Res<'w, PipelineCache>,
    variants: ResMut<'w, SpecializedRenderPipelines<WaterPipeline>>,
    uniforms: Res<'w, ViewUniforms>,
    pipeline: Res<'w, WaterPipeline>,
    water: WaterSceneBindings<'w>,
}

/// Shared optical bounds, per-view water switch, biome tint and sky light used by all
/// submerged draws.
#[derive(SystemParam)]
pub struct WaterSceneBindings<'w> {
    scene: Option<Res<'w, WaterScene>>,
    sky: Option<Res<'w, SkyLight>>,
    buffers: Res<'w, RenderAssets<GpuShaderBuffer>>,
    biome: Option<Res<'w, BiomeMap>>,
    images: Res<'w, RenderAssets<GpuImage>>,
}

/// The GPU side of [`WaterSceneBindings`], borrowed for one frame's bind groups.
#[derive(typed_builder::TypedBuilder)]
pub struct WaterGpu<'a> {
    /// Water bounds, bound where `WATER_SCENE_BINDING` says.
    pub scene: &'a Buffer,
    /// [`SkyLight`], bound at 111.
    pub sky: &'a Buffer,
    /// Bind exact IDs and palette rows separately, matching terrain and debris shaders.
    pub biome: &'a GpuImage,
    pub palette: &'a GpuImage,
}

impl WaterSceneBindings<'_> {
    /// Borrows the GPU resources when the content pack and its water hierarchy are ready to draw.
    pub fn bindings(&self) -> Option<WaterGpu<'_>> {
        let scene = self.buffers.get(&self.scene.as_ref()?.0)?;
        let sky = self.buffers.get(&self.sky.as_ref()?.0)?;
        let map = self.biome.as_ref()?;
        Some(
            WaterGpu::builder()
                .scene(&scene.buffer)
                .sky(&sky.buffer)
                .biome(self.images.get(&map.image)?)
                .palette(self.images.get(&map.palette)?)
                .build(),
        )
    }
}

type ViewInputs<'a> = (
    Entity,
    &'a ViewTarget,
    &'a ViewDepthStencilTexture,
    &'a Msaa,
    &'a CameraEnvironment,
    Option<&'a WaterBindings>,
    Option<&'a WaterPixelEstimates>,
);

impl WaterBindings {
    /// Deactivation removes the extracted camera even when the view entity remains alive.
    fn release(
        event: On<'_, '_, Remove<(ExtractedCamera, CameraEnvironment)>>,
        mut commands: Commands<'_, '_>,
    ) {
        commands
            .entity(event.entity)
            .try_remove::<(Self, WaterPixelEstimates)>();
    }

    /// Warms the pass in air and rebuilds the bind group only when a GPU resource changes.
    fn prepare(
        mut commands: Commands<'_, '_>,
        mut gpu: WaterResources<'_>,
        views: Query<'_, '_, ViewInputs<'_>>,
    ) {
        let Some(buffer) = gpu.uniforms.uniforms.buffer().map(Buffer::id)
        else {
            return;
        };
        let Some(water) = gpu.water.bindings() else {
            return;
        };
        for (entity, target, depth, msaa, environment, previous, estimates) in
            &views
        {
            let size = target.main_texture().size();
            if *msaa == Msaa::Sample4 && environment.underwater {
                // Streamed scene buffers and camera uniforms can change without resizing the image.
                if estimates
                    .is_none_or(|pixel| pixel.view.texture().size() != size)
                {
                    commands
                        .entity(entity)
                        .insert(WaterPixelEstimates::new(&gpu, size));
                }
            } else if estimates.is_some() {
                commands.entity(entity).remove::<WaterPixelEstimates>();
            }
            let Some(depth) =
                depth.attachment.depth_stencil_views().depth_only_view()
            else {
                continue;
            };
            let sources = (
                depth.id(),
                buffer,
                water.scene.id(),
                water.sky.id(),
                water.biome.texture_view.id(),
                water.palette.texture_view.id(),
            );
            let stage = if *msaa == Msaa::Sample4 {
                WaterStage::Resolve
            } else {
                WaterStage::Direct
            };
            let pipeline = gpu.variants.specialize(
                &gpu.cache,
                &gpu.pipeline,
                (target.main_texture_format(), *msaa, stage),
            );
            if previous.is_some_and(|b| {
                b.sources == sources && b.pipelines.composite == pipeline
            }) {
                continue;
            }
            let group = gpu.device.create_bind_group(
                "water volume view",
                &gpu.cache.get_bind_group_layout(gpu.pipeline.layout(*msaa)),
                &BindGroupEntries::with_indices((
                    (0, &gpu.uniforms.uniforms),
                    (1, depth),
                    (2, water.scene.as_entire_binding()),
                    (105, &water.biome.texture_view),
                    (106, &water.palette.texture_view),
                    (111, water.sky.as_entire_binding()),
                )),
            );
            let estimate = (*msaa == Msaa::Sample4).then(|| {
                gpu.variants.specialize(
                    &gpu.cache,
                    &gpu.pipeline,
                    (
                        WaterPixelEstimates::FORMAT,
                        Msaa::Sample4,
                        WaterStage::Estimate,
                    ),
                )
            });
            commands.entity(entity).insert(Self {
                sources,
                pipelines: WaterPipelines {
                    composite: pipeline,
                    estimate,
                },
                group,
            });
        }
    }
}
