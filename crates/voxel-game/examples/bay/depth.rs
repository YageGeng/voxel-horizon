//! Counts pixels with identical depth samples in a separate, untimed run.

use std::sync::{Arc, OnceLock};

use super::{Bay, BayOutput};
use bevy::{
    core_pipeline::{Core3dSystems, schedule::Core3d},
    prelude::*,
    render::{
        RenderApp, RenderStartup,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::{
            binding_types::{
                storage_buffer, texture_2d, texture_depth_2d_multisampled,
            },
            *,
        },
        renderer::{RenderContext, RenderDevice, ViewQuery},
        view::ViewDepthStencilTexture,
    },
    shader::ShaderCacheError,
};
use voxel_render::WaterPixelEstimates;

/// One settled compute dispatch publishes both counters after its staging buffer is mapped.
#[derive(Clone, Default, Resource, ExtractResource)]
#[extract_app(RenderApp)]
pub(super) struct Coverage(Arc<OnceLock<Result<UVec2, String>>>);

impl Coverage {
    /// Publishes the asynchronous GPU result to the main world.
    pub(super) fn complete(&self, result: Result<UVec2, String>) {
        let result = result.and_then(|counts| {
            let pixels = Bay::SIZE.element_product();
            if counts.max_element() > pixels {
                return Err(format!(
                    "coverage counts {counts} exceed {pixels} pixels"
                ));
            }
            Ok(counts)
        });
        let _ = self.0.set(result);
    }

    /// Requests one readback after warm-up and reports its counters together.
    pub(super) fn collect(
        mut frames: Local<'_, usize>,
        request: Option<Res<'_, Self>>,
        mut output: BayOutput<'_, '_>,
    ) {
        if *frames < Bay::WARMUP {
            *frames += 1;
            return;
        }
        if *frames == Bay::WARMUP {
            output.commands.init_resource::<Self>();
            *frames += 1;
            return;
        }
        let Some(result) = request.as_ref().and_then(|r| r.0.get()) else {
            return;
        };
        match result {
            Ok(counts) => {
                let pixels = Bay::SIZE.element_product();
                for (label, count) in [
                    ("identical depth", counts.x),
                    ("shared optical estimate", counts.y),
                ] {
                    println!(
                        "{label}: {count}/{pixels} ({:.2}%)",
                        100. * f64::from(count) / f64::from(pixels)
                    );
                }
                output.finish();
            },
            Err(error) => {
                tracing::error!("Cannot read bay coverage counters: {error}");
                output.exit.write(AppExit::error());
            },
        }
        output.commands.remove_resource::<Self>();
    }
}

/// Compute resources used only by the depth census.
#[derive(Resource)]
pub(super) struct Census {
    pipeline: CachedComputePipelineId,
    count: Buffer,
}

impl Census {
    /// Installs the readback after the scene depth has been produced.
    pub(super) fn register(app: &mut App) {
        app.add_plugins(ExtractResourcePlugin::<Coverage>::default())
            .add_systems(Last, Coverage::collect.run_if(Bay::ready));
        app.sub_app_mut(RenderApp)
            .add_systems(RenderStartup, Self::prepare)
            .add_systems(
                Core3d,
                Self::count
                    .after(Core3dSystems::MainPass)
                    .run_if(resource_exists::<Coverage>),
            );
    }

    /// Queues the WESL compute pipeline only for coverage runs.
    fn prepare(
        assets: Res<'_, AssetServer>,
        cache: Res<'_, PipelineCache>,
        device: Res<'_, RenderDevice>,
        mut commands: Commands<'_, '_>,
    ) {
        let layout = BindGroupLayoutDescriptor::new(
            "bay census",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    texture_depth_2d_multisampled(),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    storage_buffer::<UVec2>(false),
                ),
            ),
        );
        let pipeline =
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some("bay depth census".into()),
                layout: vec![layout],
                shader: assets.load("shaders/bay_census.wesl"),
                entry_point: Some("count".into()),
                // Each workgroup accumulates into two local atomic counters.
                zero_initialize_workgroup_memory: true,
                ..default()
            });
        let count = device.create_buffer(&BufferDescriptor {
            label: Some("matching depths"),
            size: 8,
            usage: BufferUsages::STORAGE
                | BufferUsages::COPY_SRC
                | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        commands.insert_resource(Self { pipeline, count });
    }

    /// Copies both counters from a single dispatch and only reads them after mapping completes.
    fn count(
        census: Res<'_, Self>,
        cache: Res<'_, PipelineCache>,
        request: Res<'_, Coverage>,
        mut submitted: Local<'_, bool>,
        view: ViewQuery<
            '_,
            '_,
            (&ViewDepthStencilTexture, Option<&WaterPixelEstimates>),
        >,
        mut ctx: RenderContext<'_, '_>,
    ) {
        if *submitted {
            return;
        }
        // Bevy retries missing shader assets and imports while the asset server loads them.
        let pipeline = match cache.get_compute_pipeline_state(census.pipeline) {
            CachedPipelineState::Ok(Pipeline::ComputePipeline(pipeline)) => {
                pipeline
            },
            CachedPipelineState::Err(
                error @ (ShaderCacheError::ProcessShaderError(_)
                | ShaderCacheError::CreateShaderModule(_)),
            ) => {
                request.complete(Err(error.to_string()));
                *submitted = true;
                return;
            },
            _ => return,
        };
        let (depth, Some(overlay)) = view.into_inner() else {
            return;
        };
        let Some(texture) =
            depth.attachment.depth_stencil_views().depth_only_view()
        else {
            return;
        };
        let group = ctx.render_device().create_bind_group(
            "bay census",
            &pipeline.get_bind_group_layout(0).into(),
            &BindGroupEntries::sequential((
                texture,
                overlay.view(),
                census.count.as_entire_binding(),
            )),
        );
        let staging = ctx.render_device().create_buffer(&BufferDescriptor {
            label: Some("bay coverage readback"),
            size: 8,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let encoder = ctx.command_encoder();
        encoder.clear_buffer(&census.count, 0, None);
        let mut pass =
            encoder.begin_compute_pass(&ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(
            super::Bay::SIZE.x.div_ceil(8),
            super::Bay::SIZE.y.div_ceil(8),
            1,
        );
        drop(pass);
        encoder.copy_buffer_to_buffer(&census.count, 0, &staging, 0, 8);
        let mapped = staging.clone();
        let request = request.into_inner().clone();
        encoder.map_buffer_on_submit(
            &staging,
            MapMode::Read,
            ..,
            move |status| {
                let counts = status.map_err(|e| e.to_string()).and_then(|()| {
                    let bytes = mapped
                        .get_mapped_range(..)
                        .map_err(|e| e.to_string())?;
                    encase::StorageBuffer::new(&*bytes)
                        .create::<UVec2>()
                        .map_err(|e| e.to_string())
                });
                request.complete(counts);
            },
        );
        *submitted = true;
    }
}
