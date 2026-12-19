//! Encodes per-view water estimates and the final multisample composite.

use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::prelude::*;
use bevy::render::{
    camera::ExtractedCamera,
    render_resource::*,
    renderer::{RenderContext, ViewQuery},
    view::{ViewTarget, ViewUniformOffset},
};

use crate::pipeline::FullscreenPass;

use crate::ClassicView;

use super::{
    CameraEnvironment,
    pipeline::{WaterBindings, WaterPipeline, WaterPixelEstimates},
};

/// GPU span label of the underwater attenuation pass. Benchmarks match their timings by it.
pub const UNDERWATER_ATTENUATION_PASS: &str = "underwater attenuation";

/// All views use the same volume geometry; bindings follow the lifetime of the depth target.
type WaterView<'a> = (
    Option<&'a CameraEnvironment>,
    Has<ClassicView>,
    Option<&'a WaterBindings>,
    Option<&'a WaterPixelEstimates>,
    &'a ViewTarget,
    &'a ViewUniformOffset,
    &'a ExtractedCamera,
    Option<&'a MainPassResolutionOverride>,
);

impl WaterPipeline {
    /// Blends only water in front of the first opaque surface into the existing scene color.
    pub(super) fn draw(
        view: ViewQuery<'_, '_, WaterView<'static>>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (
            Some(env),
            classic,
            Some(bindings),
            pixel,
            target,
            offset,
            camera,
            resolution,
        ) = view.into_inner()
        else {
            return;
        };
        // Classic views fog water in the voxel shader instead.
        if !env.underwater || classic {
            return;
        }
        let Some(pipeline) =
            cache.get_render_pipeline(bindings.pipelines.composite)
        else {
            return;
        };
        // Wait for both stages before modifying the view's color attachment.
        let estimate = if let Some(id) = bindings.pipelines.estimate {
            let Some(pixel) = pixel else {
                return;
            };
            let Some(pipeline) = cache.get_render_pipeline(id) else {
                return;
            };
            Some((pipeline, pixel))
        } else {
            None
        };
        let viewport = Viewport::from_viewport_and_override(
            camera.viewport.as_ref(),
            resolution,
        );
        let recorder = ctx.diagnostic_recorder();
        let encoder = ctx.command_encoder();
        // Both stages share the camera's viewport and dynamic view uniform.
        let offsets = [offset.offset];
        let pass = FullscreenPass::builder()
            .label(UNDERWATER_ATTENUATION_PASS)
            .group(&bindings.group)
            .offsets(&offsets)
            .viewport(viewport.as_ref())
            .diagnostics(recorder.as_deref())
            .build();
        if let Some((pipeline, pixel)) = estimate {
            pass.encode(
                encoder,
                pipeline,
                RenderPassColorAttachment {
                    view: pixel.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Default::default()),
                        store: StoreOp::Store,
                    },
                },
                None,
            );
        }
        pass.encode(
            encoder,
            pipeline,
            target.get_color_attachment(),
            estimate.map(|(_, pixel)| &pixel.group),
        );
    }
}
