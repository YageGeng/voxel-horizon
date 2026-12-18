//! Camera motion vectors for temporal anti-aliasing wherever the camera prepass drew nothing,
//! such as the sky and opaque meshes outside the prepass: a full-screen pass reprojects the
//! scene depth with last frame's unjittered camera. Bevy's own background pass reprojects the
//! sky from the jittered pixel instead, which misses by part of the motion. Both reprojections
//! are folded into one matrix each per view on the CPU, so a pixel costs two matrix products,
//! not three.

use bevy::app::SubApp;
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::prepass::{
    MOTION_VECTOR_PREPASS_FORMAT, MotionVectorPrepass, PreviousViewData,
    ViewPrepassTextures,
};
use bevy::core_pipeline::schedule::Core3d;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::camera::TemporalJitter;
use bevy::render::render_resource::{
    binding_types::{texture_depth_2d, uniform_buffer},
    *,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderQueue, ViewQuery,
};
use bevy::render::view::{ExtractedView, ViewDepthStencilTexture};
use bevy::render::{Render, RenderStartup, RenderSystems};

use super::{FullscreenPass, ShaderStage};

/// The pass's pipeline, shared by every view that uses temporal anti-aliasing.
#[derive(Resource)]
pub(crate) struct CameraMotion {
    layout: BindGroupLayoutDescriptor,
    pipeline: CachedRenderPipelineId,
}

/// A view's bind group, rebuilt only when one of its sources changes.
#[derive(Component)]
pub(crate) struct CameraMotionBindings {
    sources: (TextureViewId, TextureViewId, BufferId),
    group: BindGroup,
}

/// Where a pixel's clip position, built from its jittered depth, lands in this frame's and
/// last frame's unjittered clip space.
#[derive(Clone, Copy, ShaderType)]
struct Reprojection {
    current_from_clip: Mat4,
    previous_from_clip: Mat4,
}

/// Every view's [`Reprojection`], written once per frame.
#[derive(Default, Resource)]
pub(crate) struct Reprojections(DynamicUniformBuffer<Reprojection>);

/// The offset of a view's [`Reprojection`] in [`Reprojections`].
#[derive(Component)]
pub(crate) struct ReprojectionOffset(u32);

/// What a view's reprojection is built from.
type ReprojectionSources<'a> = (
    Entity,
    &'a ExtractedView,
    &'a Msaa,
    Option<&'a TemporalJitter>,
    Option<&'a PreviousViewData>,
    Option<&'a MainPassResolutionOverride>,
);

/// What the pass reads of a view while encoding.
type MotionDraw<'a> = (
    Option<&'a CameraMotionBindings>,
    &'a ViewPrepassTextures,
    Option<&'a ReprojectionOffset>,
    &'a ExtractedCamera,
    Option<&'a MainPassResolutionOverride>,
);

/// GPU resources the per-view bind groups are built from.
#[derive(SystemParam)]
struct MotionResources<'w> {
    motion: Option<Res<'w, CameraMotion>>,
    device: Res<'w, RenderDevice>,
    cache: Res<'w, PipelineCache>,
    reprojections: Res<'w, Reprojections>,
}

/// Views that need camera motion: single-sampled views with a motion vector prepass.
type MotionViews<'a> = (
    Entity,
    &'a ViewDepthStencilTexture,
    &'a ViewPrepassTextures,
    &'a Msaa,
    Option<&'a CameraMotionBindings>,
);

impl CameraMotion {
    /// Entry shader of the pass.
    const SHADER: &str = "shaders/camera_motion.wesl";

    /// Registers the pipeline, per-view bindings and the pass, which compares the prepass
    /// depth with the scene's after the opaque pass.
    pub(crate) fn register(render: &mut SubApp) {
        render
            .init_resource::<Reprojections>()
            // Removal events still reach cameras hidden by the sky's default query filter.
            .add_observer(CameraMotionBindings::release)
            .add_systems(RenderStartup, Self::initialize)
            .add_systems(
                Render,
                (
                    Reprojections::prepare
                        .in_set(RenderSystems::PrepareResources),
                    CameraMotionBindings::prepare
                        .in_set(RenderSystems::PrepareBindGroups),
                ),
            )
            .add_systems(Core3d, Self::draw.in_set(ShaderStage::Deferred));
    }

    /// Queues the single pipeline: one sample, writing only the motion vector attachment.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        cache: Res<'_, PipelineCache>,
        fullscreen: Res<'_, FullscreenShader>,
    ) {
        let layout = BindGroupLayoutDescriptor::new(
            "camera motion",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    uniform_buffer::<Reprojection>(true),
                    texture_depth_2d(),
                    texture_depth_2d(),
                ),
            ),
        );
        let shader = assets.load(Self::SHADER);
        let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
            label: Some("camera motion".into()),
            layout: vec![layout.clone()],
            vertex: fullscreen.to_vertex_state(),
            fragment: Some(FragmentState {
                shader,
                targets: vec![Some(ColorTargetState {
                    format: MOTION_VECTOR_PREPASS_FORMAT,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        });
        commands.insert_resource(Self { layout, pipeline });
    }

    /// Writes camera motion for every pixel whose nearest surface the prepass did not draw.
    fn draw(
        view: ViewQuery<'_, '_, MotionDraw<'static>>,
        motion: Option<Res<'_, Self>>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (bindings, prepass, offset, camera, resolution) = view.into_inner();
        let (Some(bindings), Some(offset), Some(target), Some(motion)) =
            (bindings, offset, prepass.motion_vectors.as_ref(), motion)
        else {
            return;
        };
        let Some(pipeline) = cache.get_render_pipeline(motion.pipeline) else {
            return;
        };
        let viewport = Viewport::from_viewport_and_override(
            camera.viewport.as_ref(),
            resolution,
        );
        let offsets = [offset.0];
        let recorder = ctx.diagnostic_recorder();
        FullscreenPass::builder()
            .label("camera motion")
            .group(&bindings.group)
            .offsets(&offsets)
            .viewport(viewport.as_ref())
            .diagnostics(recorder.as_deref())
            .build()
            .encode(
                ctx.command_encoder(),
                pipeline,
                // Clears like the prepass would if this is the attachment's first use this
                // frame, so pixels the shader discards hold zero motion.
                target.get_attachment(),
                None,
            );
    }
}

impl CameraMotionBindings {
    /// Suspension removes the extracted view even if the camera retains its motion prepass.
    fn release(
        event: On<'_, '_, Remove<(ExtractedView, MotionVectorPrepass)>>,
        mut commands: Commands<'_, '_>,
    ) {
        commands.entity(event.entity).try_remove::<Self>();
    }

    /// Binds the scene depth, the prepass depth and the reprojection buffer for each view that
    /// needs camera motion; rebuilds only when one of them changes.
    fn prepare(
        mut commands: Commands<'_, '_>,
        gpu: MotionResources<'_>,
        // Retained attachments alone cannot make a deactivated camera drawable again.
        views: Query<
            '_,
            '_,
            MotionViews<'_>,
            (With<ExtractedView>, With<MotionVectorPrepass>),
        >,
    ) {
        let MotionResources {
            motion,
            device,
            cache,
            reprojections,
        } = gpu;
        let (Some(motion), Some(buffer)) = (motion, reprojections.0.buffer())
        else {
            return;
        };
        for (entity, depth, prepass, msaa, bound) in &views {
            // A view can retain its motion prepass while switching to MSAA.
            // Never use the previous single-sample binding with the new attachment.
            if *msaa != Msaa::Off {
                if bound.is_some() {
                    commands.entity(entity).remove::<Self>();
                }
                continue;
            }
            let (Some(scene), Some(entities)) = (
                depth.attachment.depth_stencil_views().depth_only_view(),
                prepass.depth_only_view(),
            ) else {
                continue;
            };
            let sources = (scene.id(), entities.id(), buffer.id());
            if bound.is_some_and(|b| b.sources == sources) {
                continue;
            }
            let group = device.create_bind_group(
                "camera motion",
                &cache.get_bind_group_layout(&motion.layout),
                &BindGroupEntries::sequential((
                    &reprojections.0,
                    scene,
                    entities,
                )),
            );
            commands.entity(entity).insert(Self { sources, group });
        }
    }
}

impl Reprojection {
    /// The reprojection of a view drawn with `jitter`, whose camera stood at `previous` last
    /// frame; a view without a previous frame does not move. The jittered projection is
    /// rebuilt exactly as Bevy builds the view uniform.
    fn new(
        view: &ExtractedView,
        jitter: Option<&TemporalJitter>,
        previous: Option<&PreviousViewData>,
        resolution: Option<&MainPassResolutionOverride>,
    ) -> Self {
        let size = resolution.map_or_else(
            || view.viewport.zw().as_vec2(),
            |override_| override_.0.as_vec2(),
        );
        let unjittered = view.clip_from_view;
        let mut jittered = unjittered;
        if let Some(jitter) = jitter {
            jitter.jitter_projection(&mut jittered, size);
        }
        let view_from_clip = jittered.inverse();
        let world_from_view = view.world_from_view.to_matrix();
        let previous_clip_from_world = previous.map_or_else(
            || unjittered * world_from_view.inverse(),
            |previous| previous.unjittered_clip_from_world,
        );
        Self {
            current_from_clip: unjittered * view_from_clip,
            previous_from_clip: previous_clip_from_world
                * world_from_view
                * view_from_clip,
        }
    }
}

impl Reprojections {
    /// Writes the reprojection of every single-sampled view with a motion vector prepass and
    /// records where each one lies.
    fn prepare(
        mut commands: Commands<'_, '_>,
        mut reprojections: ResMut<'_, Self>,
        device: Res<'_, RenderDevice>,
        queue: Res<'_, RenderQueue>,
        views: Query<
            '_,
            '_,
            ReprojectionSources<'_>,
            With<MotionVectorPrepass>,
        >,
    ) {
        let Some(mut writer) =
            reprojections
                .0
                .get_writer(views.iter().len(), &device, &queue)
        else {
            return;
        };
        for (entity, view, msaa, jitter, previous, resolution) in &views {
            // Temporal anti-aliasing requires single-sampled views.
            if *msaa != Msaa::Off {
                continue;
            }
            let reprojection =
                Reprojection::new(view, jitter, previous, resolution);
            commands
                .entity(entity)
                .insert(ReprojectionOffset(writer.write(&reprojection)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        app::PluginsState,
        camera::RenderTarget,
        render::{
            RenderApp, RenderPlugin,
            pipelined_rendering::PipelinedRenderingPlugin,
            renderer::RenderAdapterInfo, sync_world::RenderEntity,
        },
        window::ExitCondition,
        winit::WinitPlugin,
    };
    use std::time::{Duration, Instant};

    /// Read the render entity directly so a suspended camera cannot hide stale GPU bindings.
    #[test]
    #[ignore = "requires a graphics adapter for camera motion bindings"]
    fn suspended_camera_releases_motion_bindings_until_single_sample_resume() {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../assets"
                    )
                    .into(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<bevy::log::LogPlugin>()
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>(),
        )
        .add_plugins(crate::VoxelRenderPlugin);
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.plugins_state() == PluginsState::Adding {
            assert!(Instant::now() < deadline, "renderer startup timed out");
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        eprintln!("motion on {}", world.resource::<RenderAdapterInfo>().name);
        let target = world.resource_mut::<Assets<Image>>().add(
            Image::new_target_texture(
                64,
                64,
                TextureFormat::Rgba8UnormSrgb,
                None,
            ),
        );
        let camera = world
            .spawn((
                Camera3d::default(),
                crate::CameraEnvironment::default(),
                RenderTarget::Image(target.into()),
                MotionVectorPrepass,
                Msaa::Off,
            ))
            .id();
        // Keep the prepass on the authoring camera throughout suspension and sample changes.
        for _ in 0..5 {
            app.update();
        }
        let view = app.world().get::<RenderEntity>(camera).unwrap().id();
        let observed = [
            (true, Msaa::Off),
            (false, Msaa::Off),
            (false, Msaa::Sample4),
            (true, Msaa::Sample4),
            (true, Msaa::Off),
            (false, Msaa::Off),
            (true, Msaa::Off),
        ]
        .map(|(active, samples)| {
            let world = app.world_mut();
            world.get_mut::<Camera>(camera).unwrap().is_active = active;
            world.entity_mut(camera).insert(samples);
            app.update();
            let render = app.sub_app(RenderApp).world();
            assert_eq!(render.get::<ExtractedView>(view).is_some(), active);
            render.get::<CameraMotionBindings>(view).is_some()
        });
        assert_eq!(observed, [true, false, false, false, true, false, true]);
    }
}
