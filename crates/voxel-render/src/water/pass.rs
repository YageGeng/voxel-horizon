//! Encodes per-view water estimates and the final multisample composite.

use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::prelude::*;
use bevy::render::{
    camera::ExtractedCamera,
    diagnostic::RecordDiagnostics,
    render_resource::*,
    renderer::{RenderContext, ViewQuery},
    view::{ViewTarget, ViewUniformOffset},
};

use super::{
    CameraEnvironment,
    pipeline::{WaterBindings, WaterPipeline, WaterPixelEstimates},
};

/// All views use the same volume geometry; bindings follow the lifetime of the depth target.
type WaterView<'a> = (
    Option<&'a CameraEnvironment>,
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
        if !env.underwater {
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
        let diagnostics = recorder.as_deref();
        let span = diagnostics.time_span(encoder, "underwater_attenuation");
        let pass = FullscreenPass {
            group: &bindings.group,
            offset: offset.offset,
            viewport: viewport.as_ref(),
        };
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
        span.end(encoder);
    }
}

/// Both stages share the camera's viewport and dynamic view uniform.
struct FullscreenPass<'a> {
    group: &'a BindGroup,
    offset: u32,
    viewport: Option<&'a Viewport>,
}

impl FullscreenPass<'_> {
    /// Uses identical viewport and uniform offsets in both stages, including split-screen views.
    fn encode(
        &self,
        encoder: &mut CommandEncoder,
        pipeline: &RenderPipeline,
        target: RenderPassColorAttachment<'_>,
        overlay: Option<&BindGroup>,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("underwater attenuation"),
            color_attachments: &[Some(target)],
            ..default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, self.group, &[self.offset]);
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
