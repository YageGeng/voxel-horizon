//! Shader stages named after Iris's pipeline stages (so far only its deferred stage), pinned
//! to points of Bevy's `Core3d` render schedule, so each effect joins the stage it belongs to
//! instead of ordering itself against individual Bevy systems; and the full-screen pass the
//! stages' effects draw with.

mod motion;
mod scale;
mod shafts;

use bevy::camera::CameraUpdateSystems;
use bevy::camera::Viewport;
use bevy::core_pipeline::Core3dSystems;
use bevy::core_pipeline::core_3d::main_opaque_pass_3d;
use bevy::core_pipeline::schedule::Core3d;
use bevy::pbr::MeshPipelineViewLayoutKey;
use bevy::pbr::main_transmissive_pass_3d;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::diagnostic::{DiagnosticsRecorder, RecordDiagnostics};
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::render_resource::{
    BindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState,
    CommandEncoder, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline,
};
use bevy::shader::ShaderDefVal;
use bevy::sprite_render::Material2dPlugin;
use bevy::ui::UiSystems;

pub(crate) use motion::CameraMotion;
pub use scale::ScaledFrame;
pub use shafts::LightShafts;
use shafts::ShaftsPipeline;

/// Stages of the render schedule this crate's passes join. The names follow Iris, not Bevy's
/// deferred renderer, which this game does not use.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub(crate) enum ShaderStage {
    /// After the opaque scene: passes that read the prepass's own depth, which holds only
    /// what the prepass drew, such as the camera motion vectors of the sky.
    Deferred,
    /// After [`Self::Deferred`] and before blended surfaces, which draw in the transmissive
    /// pass in views with a scene color copy and in the transparent pass otherwise: passes
    /// that overwrite the prepass depth with the whole opaque scene for blended surfaces to
    /// read, such as the water bed depth copy.
    DeferredDepth,
    /// After [`Self::DeferredDepth`], whose copy completes the prepass depth with the whole
    /// opaque scene, and before underwater caustics and blended surfaces: passes that darken
    /// the opaque scene from its depth, such as screen-space ambient occlusion.
    Occlusion,
    /// After the scene, multisampling resolved, and before temporal anti-aliasing: passes
    /// that add light over the finished scene, such as light shafts.
    Composite,
}

/// Places the shader stages in the render schedule and registers the passes this module owns.
pub(crate) struct ShaderPipelinePlugin;

impl Plugin for ShaderPipelinePlugin {
    /// Orders the stages once; passes then only name their stage. Light shafts read the
    /// fog and the time of day in the render world. Render scaling runs in the main world,
    /// after the options reach the cameras and before Bevy sizes their targets and the
    /// interface picks its camera.
    fn build(&self, app: &mut App) {
        app.add_plugins((
            Material2dPlugin::<scale::UpscaleMaterial>::default(),
            ExtractComponentPlugin::<LightShafts>::default(),
            ExtractResourcePlugin::<crate::FogBuffer>::default(),
            ExtractResourcePlugin::<crate::DayTime>::default(),
        ))
        .add_systems(
            PostUpdate,
            (ScaledFrame::follow, ScaledFrame::assign_ui_camera)
                .chain()
                .after(crate::ShaderOptions::apply_changes)
                .before(CameraUpdateSystems)
                .before(UiSystems::Prepare),
        );
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render.configure_sets(
            Core3d,
            (
                ShaderStage::Deferred,
                ShaderStage::DeferredDepth,
                ShaderStage::Occlusion,
            )
                .chain()
                .after(main_opaque_pass_3d)
                .before(main_transmissive_pass_3d)
                .in_set(Core3dSystems::MainPass),
        );
        render.configure_sets(
            Core3d,
            ShaderStage::Composite
                .in_set(Core3dSystems::EarlyPostProcess)
                .before(bevy::anti_alias::taa::temporal_anti_alias),
        );
        CameraMotion::register(render);
        ShaftsPipeline::register(render);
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
    /// Records the pass's GPU time under its label while render diagnostics are on.
    #[builder(default)]
    pub(crate) diagnostics: Option<&'a DiagnosticsRecorder>,
}

impl FullscreenPass<'_> {
    /// Shader defs a full-screen pass binding Bevy's mesh view bind group at group 0 needs
    /// for the view layout `key`: its sample count, prepass depth and atmosphere, and the
    /// shadow filter the voxel materials use.
    pub(crate) fn mesh_view_defs(
        key: MeshPipelineViewLayoutKey,
    ) -> Vec<ShaderDefVal> {
        let mut defs = vec!["SHADOW_FILTER_METHOD_HARDWARE_2X2".into()];
        for (flag, def) in [
            (MeshPipelineViewLayoutKey::MULTISAMPLED, "MULTISAMPLED"),
            (MeshPipelineViewLayoutKey::DEPTH_PREPASS, "DEPTH_PREPASS"),
            (MeshPipelineViewLayoutKey::ATMOSPHERE, "ATMOSPHERE"),
        ] {
            if key.contains(flag) {
                defs.push(def.into());
            }
        }
        defs
    }

    /// Blending that adds the pass's color, scaled by `factor`, to the view's color and
    /// keeps the view's alpha.
    pub(crate) const fn additive(factor: BlendFactor) -> BlendState {
        BlendState {
            color: BlendComponent {
                src_factor: factor,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::Zero,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        }
    }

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
        let span = self.diagnostics.pass_span(&mut pass, self.label);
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
        span.end(&mut pass);
    }
}
