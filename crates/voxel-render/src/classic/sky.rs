//! The classic sky: a full-screen pass over every classic view that paints the background
//! the opaque scene left with the classic game's sky colors, where the atmosphere would
//! draw its sky with shaders on, and with the water fog while the eye is under water. A
//! depth test against the view's depth lets it draw only where nothing opaque did, including
//! debris that never enters the prepass. It binds Bevy's mesh view bind group at group 0
//! for the view and the sun.

use bevy::app::SubApp;
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::core_3d::CORE_3D_DEPTH_FORMAT;
use bevy::core_pipeline::schedule::Core3d;
use bevy::ecs::system::SystemParam;
use bevy::pbr::{
    MeshPipelineViewLayoutKey, MeshPipelineViewLayouts, MeshViewBindGroup,
    ViewKeyCache,
};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::render_resource::{
    CachedRenderPipelineId, ColorTargetState, ColorWrites, CompareFunction,
    DepthBiasState, DepthStencilState, FragmentState, MultisampleState,
    PipelineCache, RenderPipelineDescriptor, SpecializedRenderPipeline,
    SpecializedRenderPipelines, StencilState, StoreOp, TextureFormat,
};
use bevy::render::renderer::{RenderContext, ViewQuery};
use bevy::render::view::{ExtractedView, ViewDepthStencilTexture, ViewTarget};
use bevy::render::{Render, RenderStartup, RenderSystems};

use super::ClassicView;
use crate::CameraEnvironment;
use crate::pipeline::{FullscreenPass, ShaderStage};

/// The classic sky pass's shader and the layouts it draws with.
#[derive(Resource)]
pub(super) struct ClassicSky {
    /// The full-screen sky shader.
    shader: Handle<Shader>,
    /// Bevy's mesh view layouts, one per view key, for group 0.
    view_layouts: MeshPipelineViewLayouts,
    /// The full-screen triangle.
    fullscreen: FullscreenShader,
}

/// What selects a sky pipeline: the view's mesh layout, the main pass's color format and
/// sample count, which the pass draws into, and whether the eye is under water.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct ClassicSkyKey {
    view: MeshPipelineViewLayoutKey,
    format: TextureFormat,
    samples: u32,
    underwater: bool,
}

/// What specializing a view's sky pipeline reads.
#[derive(SystemParam)]
struct SkyPipelines<'w> {
    keys: Res<'w, ViewKeyCache>,
    cache: Res<'w, PipelineCache>,
    sky: Res<'w, ClassicSky>,
    variants: ResMut<'w, SpecializedRenderPipelines<ClassicSky>>,
}

impl SkyPipelines<'_> {
    /// The sky pipeline of `view`, drawing into `target` with `msaa` for an eye under water
    /// when `underwater`, once Bevy has keyed the view's mesh layout.
    fn pipeline(
        &mut self,
        view: &ExtractedView,
        target: &ViewTarget,
        msaa: Msaa,
        underwater: bool,
    ) -> Option<CachedRenderPipelineId> {
        let mesh_key = *self.keys.get(&view.retained_view_entity)?;
        let key = ClassicSkyKey {
            view: mesh_key.into(),
            format: target.main_texture_format(),
            samples: msaa.samples(),
            underwater,
        };
        Some(self.variants.specialize(&self.cache, &self.sky, key))
    }
}

/// A classic view's sky pipeline for this frame.
#[derive(Component)]
pub(super) struct ViewClassicSky(CachedRenderPipelineId);

/// What a classic view's sky pipeline is specialized from.
type SkyViews<'a> = (
    Entity,
    &'a ExtractedView,
    &'a ViewTarget,
    &'a Msaa,
    Option<&'a CameraEnvironment>,
);

/// What a view's sky pass reads: its pipeline, target, depth, mesh view bind group and
/// viewport.
type SkyPass<'a> = (
    Option<&'a ViewClassicSky>,
    &'a ViewTarget,
    &'a ViewDepthStencilTexture,
    &'a MeshViewBindGroup,
    &'a ExtractedCamera,
    Option<&'a MainPassResolutionOverride>,
);

impl ClassicSky {
    /// Entry shader of the pass.
    const SHADER: &str = "shaders/classic_sky.wesl";

    /// Registers the pipeline, the per-view preparation and the pass, which paints the sky
    /// after the opaque scene and before blended surfaces draw over it.
    pub(super) fn register(render: &mut SubApp) {
        render
            .init_resource::<SpecializedRenderPipelines<Self>>()
            // After Bevy builds the mesh view layouts the pass binds at group 0.
            .add_systems(
                RenderStartup,
                Self::initialize.after(bevy::pbr::MeshPipelineSystems),
            )
            .add_systems(
                Render,
                ViewClassicSky::prepare.in_set(RenderSystems::PrepareResources),
            )
            .add_systems(
                Core3d,
                ViewClassicSky::draw.in_set(ShaderStage::Deferred),
            );
    }

    /// Loads the shader.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        view_layouts: Res<'_, MeshPipelineViewLayouts>,
        fullscreen: Res<'_, FullscreenShader>,
    ) {
        commands.insert_resource(Self {
            shader: assets.load(Self::SHADER),
            view_layouts: view_layouts.clone(),
            fullscreen: fullscreen.clone(),
        });
    }
}

impl SpecializedRenderPipeline for ClassicSky {
    type Key = ClassicSkyKey;

    /// One pipeline per key. The sky replaces the background: the full-screen triangle lies
    /// at depth 0, where reversed depth leaves the background, so a greater-or-equal test
    /// passes only there and every surface keeps its color.
    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut shader_defs = FullscreenPass::mesh_view_defs(key.view);
        if key.underwater {
            shader_defs.push("CLASSIC_UNDERWATER".into());
        }
        RenderPipelineDescriptor {
            label: Some("classic sky".into()),
            layout: vec![
                self.view_layouts.get_view_layout(key.view).main_layout,
            ],
            vertex: self.fullscreen.to_vertex_state(),
            depth_stencil: Some(DepthStencilState {
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::GreaterEqual),
                stencil: StencilState::default(),
                bias: DepthBiasState::default(),
            }),
            multisample: MultisampleState {
                count: key.samples,
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs,
                targets: vec![Some(ColorTargetState {
                    format: key.format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

impl ViewClassicSky {
    /// Specializes the sky pipeline of every classic view once Bevy has keyed its mesh
    /// layout; views that left classic rendering lose theirs.
    fn prepare(
        mut commands: Commands<'_, '_>,
        views: Query<'_, '_, SkyViews<'_>, With<ClassicView>>,
        stale: Query<'_, '_, Entity, (With<Self>, Without<ClassicView>)>,
        mut pipelines: SkyPipelines<'_>,
    ) {
        for entity in &stale {
            commands.entity(entity).remove::<Self>();
        }
        for (entity, view, target, msaa, environment) in &views {
            let underwater = environment.is_some_and(|env| env.underwater);
            if let Some(pipeline) =
                pipelines.pipeline(view, target, *msaa, underwater)
            {
                commands.entity(entity).insert(Self(pipeline));
            }
        }
    }

    /// Paints the sky over the view's background, into the main pass's color attachment,
    /// multisampled where the view is, testing the view's depth without writing it.
    fn draw(
        view: ViewQuery<'_, '_, SkyPass<'static>>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (sky, target, depth, mesh_view, camera, resolution) =
            view.into_inner();
        let Some(pipeline) =
            sky.and_then(|sky| cache.get_render_pipeline(sky.0))
        else {
            return;
        };
        let viewport = Viewport::from_viewport_and_override(
            camera.viewport.as_ref(),
            resolution,
        );
        let recorder = ctx.diagnostic_recorder();
        FullscreenPass::builder()
            .label("classic sky")
            .group(&mesh_view.main)
            .offsets(&mesh_view.main_offsets)
            .viewport(viewport.as_ref())
            .diagnostics(recorder.as_deref())
            .depth(Some(depth.get_attachment(StoreOp::Store)))
            .build()
            .encode(
                ctx.command_encoder(),
                pipeline,
                target.get_color_attachment(),
                None,
            );
    }
}
