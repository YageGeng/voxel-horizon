//! Shader stages named after Iris's pipeline stages (so far only its deferred stage), pinned
//! to points of Bevy's `Core3d` render schedule, so each effect joins the stage it belongs to
//! instead of ordering itself against individual Bevy systems; and the full-screen pass the
//! stages' effects draw with.

mod motion;

use bevy::camera::Viewport;
use bevy::core_pipeline::Core3dSystems;
use bevy::core_pipeline::core_3d::{
    main_opaque_pass_3d, main_transparent_pass_3d,
};
use bevy::core_pipeline::schedule::Core3d;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::render_resource::{
    BindGroup, CommandEncoder, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline,
};

pub(crate) use motion::TerrainMotion;

/// Stages of the render schedule this crate's passes join. The names follow Iris, not Bevy's
/// deferred renderer, which this game does not use.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub(crate) enum ShaderStage {
    /// After the opaque scene: passes that read the prepass's own depth, which holds only
    /// what the prepass drew, such as the terrain motion vectors.
    Deferred,
    /// After [`Self::Deferred`] and before blended surfaces: passes that overwrite the
    /// prepass depth with the whole opaque scene for blended surfaces to read, such as the
    /// water bed depth copy.
    DeferredDepth,
}

/// Places the shader stages in the render schedule and registers the passes this module owns.
pub(crate) struct ShaderPipelinePlugin;

impl Plugin for ShaderPipelinePlugin {
    /// Orders the stages once; passes then only name their stage.
    fn build(&self, app: &mut App) {
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render.configure_sets(
            Core3d,
            (ShaderStage::Deferred, ShaderStage::DeferredDepth)
                .chain()
                .after(main_opaque_pass_3d)
                .before(main_transparent_pass_3d)
                .in_set(Core3dSystems::MainPass),
        );
        TerrainMotion::register(render);
    }
}

/// A full-screen triangle drawn over a view's viewport with one bind group of per-view
/// uniforms; split-screen views keep their own viewport.
#[derive(typed_builder::TypedBuilder)]
pub(crate) struct FullscreenPass<'a> {
    /// Debug label of the render pass.
    pub(crate) label: &'static str,
    /// Bind group 0 of the pipeline.
    pub(crate) group: &'a BindGroup,
    /// Dynamic offsets into bind group 0, one per dynamic uniform.
    pub(crate) offsets: &'a [u32],
    /// The view's viewport, if it does not cover the whole target.
    #[builder(default)]
    pub(crate) viewport: Option<&'a Viewport>,
}

impl FullscreenPass<'_> {
    /// Draws `pipeline` into `target`, with `overlay` as bind group 1 when given.
    pub(crate) fn encode(
        &self,
        encoder: &mut CommandEncoder,
        pipeline: &RenderPipeline,
        target: RenderPassColorAttachment<'_>,
        overlay: Option<&BindGroup>,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(self.label),
            color_attachments: &[Some(target)],
            ..default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, self.group, self.offsets);
        if let Some(group) = overlay {
            pass.set_bind_group(1, group, &[]);
        }
        if let Some(v) = self.viewport {
            pass.set_viewport(
                v.physical_position.x as f32,
                v.physical_position.y as f32,
                v.physical_size.x as f32,
                v.physical_size.y as f32,
                v.depth.start,
                v.depth.end,
            );
        }
        pass.draw(0..3, 0..1);
    }
}
