//! Screen-space ambient occlusion after Complementary Reimagined's: a half-resolution pass
//! compares the opaque scene's depth with pairs of depths around each pixel, then a second
//! pass upsamples it by depth and multiplies the scene by it, blurring away its fixed noise
//! pattern in views without temporal anti-aliasing. Ambient occlusion changes slowly across
//! the screen, so half resolution looks the same at a quarter of the depth reads. Both bind
//! Bevy's mesh view bind group at group 0, for the prepass depth the water bed copy
//! completed with the whole opaque scene. The quality is part of the pipeline key, so the
//! shader's sample loop has a constant count.

use bevy::app::SubApp;
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::schedule::Core3d;
use bevy::ecs::system::SystemParam;
use bevy::pbr::{
    MeshPipelineViewLayoutKey, MeshPipelineViewLayouts, MeshViewBindGroup,
    ViewKeyCache,
};
use bevy::prelude::*;
use bevy::render::camera::{ExtractedCamera, TemporalJitter};
use bevy::render::extract_component::ExtractComponent;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    storage_buffer_read_only_sized, texture_2d,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
    BindGroupLayoutEntries, BlendComponent, BlendFactor, BlendOperation,
    BlendState, Buffer, CachedRenderPipelineId, ColorTargetState, ColorWrites,
    FragmentState, LoadOp, MultisampleState, Operations, PipelineCache,
    RenderPassColorAttachment, RenderPipelineDescriptor, ShaderStages,
    SpecializedRenderPipeline, SpecializedRenderPipelines, StoreOp,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
    TextureUsages,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::storage::GpuShaderBuffer;
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::ShaderDefVal;
use typed_builder::TypedBuilder;

use crate::pipeline::{FullscreenPass, ShaderStage};
use crate::{FogBuffer, Occlusion};

/// Screen-space ambient occlusion of a world camera, at its quality; shader options insert
/// it while on.
#[derive(Clone, Component, Copy, Debug, Eq, ExtractComponent, PartialEq)]
#[extract_app(RenderApp)]
pub struct ScreenSpaceOcclusion(pub Occlusion);

impl ScreenSpaceOcclusion {
    /// The occlusion of quality `occlusion`; none while it is off.
    #[must_use]
    pub fn of(occlusion: Occlusion) -> Option<Self> {
        (occlusion != Occlusion::Off).then_some(Self(occlusion))
    }
}

/// The two passes' shaders and their own bind group layouts; group 0 is Bevy's mesh view
/// layout for the view's key.
#[derive(Resource, TypedBuilder)]
pub(crate) struct OcclusionPipeline {
    /// The occlusion pass.
    occlusion: Handle<Shader>,
    /// The pass that multiplies the scene by the occlusion.
    apply: Handle<Shader>,
    /// The fog buffer.
    occlusion_layout: BindGroupLayoutDescriptor,
    /// The view's occlusion texture.
    apply_layout: BindGroupLayoutDescriptor,
    /// Bevy's mesh view layouts, one per view key, for group 0.
    view_layouts: MeshPipelineViewLayouts,
    /// The full-screen triangle both passes draw.
    fullscreen: FullscreenShader,
}

/// Which of the two passes a pipeline draws.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum OcclusionPass {
    /// Occlusion into the view's occlusion texture.
    Occlusion,
    /// The scene times the occlusion, into the main pass's color attachment.
    Apply {
        /// The main pass's color format.
        format: TextureFormat,
        /// The main pass's sample count.
        samples: u32,
    },
}

/// What selects an occlusion pipeline: the view's mesh layout, the quality, whether
/// temporal anti-aliasing averages the noise, and the pass. Bevy's view layout key has no
/// bit for temporal jitter, so it is keyed here.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, TypedBuilder)]
pub(crate) struct OcclusionKey {
    /// The view's mesh view layout, bound at group 0.
    view: MeshPipelineViewLayoutKey,
    /// Sample pairs and radius.
    quality: Occlusion,
    /// Whether the view jitters for temporal anti-aliasing.
    temporal: bool,
    /// The pass the pipeline draws.
    pass: OcclusionPass,
}

/// A view's pipelines for this frame.
#[derive(Clone, Copy)]
struct OcclusionPipelines {
    occlusion: CachedRenderPipelineId,
    apply: CachedRenderPipelineId,
}

/// A view's bind groups for this frame.
struct OcclusionGroups {
    occlusion: BindGroup,
    apply: BindGroup,
}

/// A view's occlusion resources for this frame: pipelines, the occlusion texture and the bind
/// groups that write and read it.
#[derive(Component)]
pub(crate) struct ViewOcclusion {
    pipelines: OcclusionPipelines,
    texture: CachedTexture,
    groups: OcclusionGroups,
}

/// What a view's occlusion is prepared from.
type OcclusionViews<'a> = (
    Entity,
    &'a ExtractedView,
    &'a ViewTarget,
    &'a Msaa,
    &'a ScreenSpaceOcclusion,
    Has<TemporalJitter>,
);

/// What a view's occlusion passes read: its prepared resources, target, mesh view bind group
/// and viewport.
type OcclusionDraw<'a> = (
    Option<&'a ViewOcclusion>,
    &'a ViewTarget,
    &'a MeshViewBindGroup,
    &'a ExtractedCamera,
    Option<&'a MainPassResolutionOverride>,
);

/// Render resources the per-view occlusion resources are built from.
#[derive(SystemParam)]
struct OcclusionResources<'w> {
    device: Res<'w, RenderDevice>,
    cache: Res<'w, PipelineCache>,
    pipeline: Res<'w, OcclusionPipeline>,
    variants: ResMut<'w, SpecializedRenderPipelines<OcclusionPipeline>>,
    textures: ResMut<'w, TextureCache>,
    keys: Res<'w, ViewKeyCache>,
    fog: Option<Res<'w, FogBuffer>>,
    buffers: Res<'w, RenderAssets<GpuShaderBuffer>>,
}

impl OcclusionPipeline {
    /// Entry shader of the occlusion pass.
    const OCCLUSION_SHADER: &str = "shaders/ssao.wesl";
    /// Entry shader of the pass that applies it.
    const APPLY_SHADER: &str = "shaders/ssao_apply.wesl";
    /// Format of the half-resolution occlusion: the share of light each pixel keeps in red,
    /// its linear view depth, which the upsample weights by, in green.
    const FORMAT: TextureFormat = TextureFormat::Rg16Float;

    /// Registers the pipeline, the per-view preparation and the passes, in
    /// [`ShaderStage::Occlusion`].
    pub(crate) fn register(render: &mut SubApp) {
        render
            .init_resource::<SpecializedRenderPipelines<Self>>()
            // After Bevy builds the mesh view layouts the passes bind at group 0.
            .add_systems(
                RenderStartup,
                Self::initialize.after(bevy::pbr::MeshPipelineSystems),
            )
            .add_systems(
                Render,
                ViewOcclusion::prepare.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Core3d,
                ViewOcclusion::draw.in_set(ShaderStage::Occlusion),
            );
    }

    /// Loads the shaders and builds the passes' own layouts.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        view_layouts: Res<'_, MeshPipelineViewLayouts>,
        fullscreen: Res<'_, FullscreenShader>,
    ) {
        let occlusion_layout = BindGroupLayoutDescriptor::new(
            "screen-space occlusion",
            &BindGroupLayoutEntries::single(
                ShaderStages::FRAGMENT,
                storage_buffer_read_only_sized(false, None),
            ),
        );
        // The apply pass loads exact texels, weighting them itself.
        let apply_layout = BindGroupLayoutDescriptor::new(
            "screen-space occlusion apply",
            &BindGroupLayoutEntries::single(
                ShaderStages::FRAGMENT,
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        );
        commands.insert_resource(
            Self::builder()
                .occlusion(assets.load(Self::OCCLUSION_SHADER))
                .apply(assets.load(Self::APPLY_SHADER))
                .occlusion_layout(occlusion_layout)
                .apply_layout(apply_layout)
                .view_layouts(view_layouts.clone())
                .fullscreen(fullscreen.clone())
                .build(),
        );
    }
}

impl SpecializedRenderPipeline for OcclusionPipeline {
    type Key = OcclusionKey;

    /// One pipeline per pass, view layout and noise. The occlusion pass overwrites its
    /// texture; the apply pass multiplies the scene's color by it and keeps its alpha.
    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut shader_defs = FullscreenPass::mesh_view_defs(key.view);
        shader_defs.extend([
            ShaderDefVal::UInt(
                "OCCLUSION_ITERATIONS".into(),
                key.quality.iterations(),
            ),
            ShaderDefVal::UInt(
                "OCCLUSION_SCALE_MILLI".into(),
                key.quality.scale_milli(),
            ),
        ]);
        if key.temporal {
            shader_defs.push("OCCLUSION_TEMPORAL".into());
        }
        let (label, shader, layout, format, samples, blend) = match key.pass {
            OcclusionPass::Occlusion => (
                "screen-space occlusion",
                &self.occlusion,
                &self.occlusion_layout,
                Self::FORMAT,
                1,
                None,
            ),
            OcclusionPass::Apply { format, samples } => (
                "screen-space occlusion apply",
                &self.apply,
                &self.apply_layout,
                format,
                samples,
                // scene × occlusion.
                Some(BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::Src,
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
            multisample: MultisampleState {
                count: samples,
                ..default()
            },
            fragment: Some(FragmentState {
                shader: shader.clone(),
                shader_defs,
                targets: vec![Some(ColorTargetState {
                    format,
                    blend,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

impl OcclusionResources<'_> {
    /// The fog buffer on the GPU, once the materials created it and it was uploaded.
    fn fog_buffer(&self) -> Option<Buffer> {
        let fog = self.fog.as_ref()?;
        Some(self.buffers.get(&fog.0)?.buffer.clone())
    }

    /// Both passes' pipelines of a view with mesh layout `view`, `quality` and noise
    /// `temporal`, applying into a main pass of `format` and `samples`.
    fn pipelines(
        &mut self,
        view: MeshPipelineViewLayoutKey,
        quality: Occlusion,
        temporal: bool,
        format: TextureFormat,
        samples: u32,
    ) -> OcclusionPipelines {
        let mut specialize = |pass| {
            let key = OcclusionKey::builder()
                .view(view)
                .quality(quality)
                .temporal(temporal)
                .pass(pass)
                .build();
            self.variants.specialize(&self.cache, &self.pipeline, key)
        };
        OcclusionPipelines {
            occlusion: specialize(OcclusionPass::Occlusion),
            apply: specialize(OcclusionPass::Apply { format, samples }),
        }
    }

    /// A half-resolution occlusion texture of `size` from Bevy's texture cache, which keeps
    /// it across frames while views ask for it.
    fn texture(&mut self, size: UVec2) -> CachedTexture {
        self.textures.get(
            &self.device,
            TextureDescriptor {
                label: Some("screen-space occlusion"),
                size: bevy::render::render_resource::Extent3d {
                    width: size.x.max(1),
                    height: size.y.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: OcclusionPipeline::FORMAT,
                usage: TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
    }

    /// Binds the fog for the occlusion pass, and the view's occlusion `texture` for the apply
    /// pass.
    fn groups(&self, fog: &Buffer, texture: &CachedTexture) -> OcclusionGroups {
        let layout = |layout| self.cache.get_bind_group_layout(layout);
        OcclusionGroups {
            occlusion: self.device.create_bind_group(
                "screen-space occlusion",
                &layout(&self.pipeline.occlusion_layout),
                &BindGroupEntries::single(fog.as_entire_binding()),
            ),
            apply: self.device.create_bind_group(
                "screen-space occlusion apply",
                &layout(&self.pipeline.apply_layout),
                &BindGroupEntries::single(&texture.default_view),
            ),
        }
    }
}

impl ViewOcclusion {
    /// Prepares every view with [`ScreenSpaceOcclusion`] for this frame: specializes its
    /// pipelines, takes its occlusion texture from the cache and binds both
    /// passes. Views whose occlusion was turned off lose last frame's resources, so the passes
    /// do not run.
    fn prepare(
        mut commands: Commands<'_, '_>,
        mut gpu: OcclusionResources<'_>,
        views: Query<'_, '_, OcclusionViews<'_>>,
        stale: Query<
            '_,
            '_,
            Entity,
            (With<Self>, Without<ScreenSpaceOcclusion>),
        >,
    ) {
        for entity in &stale {
            commands.entity(entity).remove::<Self>();
        }
        let Some(fog) = gpu.fog_buffer() else {
            return;
        };
        for (entity, view, target, msaa, occlusion, temporal) in &views {
            let Some(&mesh_key) = gpu.keys.get(&view.retained_view_entity)
            else {
                commands.entity(entity).remove::<Self>();
                continue;
            };
            let pipelines = gpu.pipelines(
                mesh_key.into(),
                occlusion.0,
                temporal,
                target.main_texture_format(),
                msaa.samples(),
            );
            let size = target.main_texture().size();
            let texture =
                gpu.texture((UVec2::new(size.width, size.height) + 1) / 2);
            let groups = gpu.groups(&fog, &texture);
            commands.entity(entity).insert(Self {
                pipelines,
                texture,
                groups,
            });
        }
    }

    /// Draws the view's occlusion into its half-resolution texture, which covers the whole
    /// target, then multiplies the main pass's color by it within the view's viewport,
    /// multisampled where the view is.
    fn draw(
        view: ViewQuery<'_, '_, OcclusionDraw<'static>>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (occlusion, target, mesh_view, camera, resolution) =
            view.into_inner();
        let Some(occlusion) = occlusion else {
            return;
        };
        let (Some(compute), Some(apply)) = (
            cache.get_render_pipeline(occlusion.pipelines.occlusion),
            cache.get_render_pipeline(occlusion.pipelines.apply),
        ) else {
            return;
        };
        let viewport = Viewport::from_viewport_and_override(
            camera.viewport.as_ref(),
            resolution,
        );
        let recorder = ctx.diagnostic_recorder();
        let pass = |label, viewport| {
            FullscreenPass::builder()
                .label(label)
                .group(&mesh_view.main)
                .offsets(&mesh_view.main_offsets)
                .viewport(viewport)
                .diagnostics(recorder.as_deref())
                .build()
        };
        let encoder = ctx.command_encoder();
        pass("screen-space occlusion", None).encode(
            encoder,
            compute,
            RenderPassColorAttachment {
                view: &occlusion.texture.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::WHITE.to_linear().into()),
                    store: StoreOp::Store,
                },
            },
            Some(&occlusion.groups.occlusion),
        );
        pass("screen-space occlusion apply", viewport.as_ref()).encode(
            encoder,
            apply,
            target.get_color_attachment(),
            Some(&occlusion.groups.apply),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pinhole camera over flat ground, a CPU model of the depth the occlusion pass reads.
    #[derive(TypedBuilder)]
    struct Model {
        /// The eye.
        eye: Vec3,
        /// Unit view direction.
        forward: Vec3,
        /// `clip_from_view[1][1]` of a 45° vertical field of view.
        p11: f32,
        /// Width over height.
        aspect: f32,
        /// Whether a wall stands at z = -10, facing the eye.
        wall: bool,
    }

    impl Model {
        /// Linear view depth in blocks along the ray through screen point `uv` (0..1, y down).
        fn depth(&self, uv: Vec2) -> f32 {
            let right = self.forward.cross(Vec3::Y).normalize();
            let up = right.cross(self.forward);
            let ndc = Vec2::new(uv.x * 2. - 1., 1. - uv.y * 2.);
            let dir = self.forward
                + right * (ndc.x * self.aspect / self.p11)
                + up * (ndc.y / self.p11);
            let mut t = f32::INFINITY;
            if dir.y < 0. {
                t = t.min(-self.eye.y / dir.y);
            }
            if self.wall && dir.z < 0. {
                t = t.min((-10. - self.eye.z) / dir.z);
            }
            // Distance along the view direction, as the depth buffer's linear depth.
            t * dir.dot(self.forward)
        }

        /// Screen point of world `point`.
        fn uv(&self, point: Vec3) -> Vec2 {
            let right = self.forward.cross(Vec3::Y).normalize();
            let up = right.cross(self.forward);
            let v = point - self.eye;
            let z = v.dot(self.forward);
            let ndc = Vec2::new(
                v.dot(right) * self.p11 / (z * self.aspect),
                v.dot(up) * self.p11 / z,
            );
            Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5)
        }

        /// The occlusion `ssao.wesl` computes at `uv` with `iterations` pairs at `scale`,
        /// averaged over its noise.
        fn occlusion(&self, uv: Vec2, iterations: u32, scale: f32) -> f32 {
            let center = self.depth(uv);
            let reach = Vec2::new(scale / self.aspect, scale) * self.p11
                / center.max(3.);
            let steps = 32;
            let total: f32 = (0..steps)
                .map(|n| {
                    let dither = (n as f32 + 0.5) / steps as f32;
                    let mut ao = 0.;
                    for i in 1..=iterations {
                        let x = i as f32 + dither;
                        let angle = (x * 1.414).fract() * std::f32::consts::PI;
                        let r = Vec2::new(angle.cos(), angle.sin()) * x
                            / iterations as f32;
                        let mut offset = r * r * reach;
                        if i % 2 == 0 {
                            offset.y = -offset.y;
                        }
                        let a = 2. * (center - self.depth(uv + offset));
                        let b = 2. * (center - self.depth(uv - offset));
                        let near =
                            (0.5 - a).clamp(0., 1.) + (0.5 - b).clamp(0., 1.);
                        let far = (0.5 * a - 1.).clamp(0., 1.)
                            + (0.5 * b - 1.).clamp(0., 1.);
                        ao += (near + far).clamp(0., 1.);
                    }
                    (ao / iterations as f32).powf(0.4)
                })
                .sum();
            total / steps as f32
        }
    }

    /// An eye at standing height looking at the ground.
    fn standing(wall: bool) -> Model {
        Model::builder()
            .eye(Vec3::new(0., 1.62, 0.))
            .forward(Vec3::new(0., -1.62, -10.).normalize())
            .p11(1. / (std::f32::consts::FRAC_PI_8).tan())
            .aspect(16. / 9.)
            .wall(wall)
            .build()
    }

    /// Open ground 10 blocks away keeps nearly all its light at both qualities: each pair's
    /// nearer and farther samples balance out on a plane.
    #[test]
    fn open_ground_is_not_occluded() {
        let model = standing(false);
        let uv = model.uv(Vec3::new(0., 0., -10.));
        for quality in [Occlusion::Low, Occlusion::High] {
            let ao = model.occlusion(
                uv,
                quality.iterations(),
                quality.scale_milli() as f32 / 1000.,
            );
            assert!(ao >= 0.97, "{quality:?}: open ground {ao}");
        }
    }

    /// Where the ground meets a wall, the wall's nearer samples darken the corner: by about
    /// 8%, as subtly as Complementary's default strength, on top of the vertex ambient
    /// occlusion.
    #[test]
    fn corners_are_occluded() {
        let model = standing(true);
        let uv = model.uv(Vec3::new(0., 0.05, -10.));
        for quality in [Occlusion::Low, Occlusion::High] {
            let ao = model.occlusion(
                uv,
                quality.iterations(),
                quality.scale_milli() as f32 / 1000.,
            );
            assert!(ao <= 0.94, "{quality:?}: corner {ao}");
        }
    }
}
