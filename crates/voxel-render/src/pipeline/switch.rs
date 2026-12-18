//! Specialize a requested camera format offscreen before handing it the live view.

use crate::{
    CameraEnvironment, ClassicView, LightShafts, ScreenSpaceOcclusion,
    WaterCaustics,
};
use bevy::platform::collections::HashSet;
use bevy::{
    anti_alias::{smaa::Smaa, taa::TemporalAntiAliasing},
    camera::{
        CameraOutputMode, CompositingSpace, Hdr, RenderTarget,
        visibility::{RenderLayers, VisibleEntities},
    },
    core_pipeline::{
        prepass::{
            DepthPrepass, MotionVectorPrepass, NoBackgroundMotionVectors,
            NormalPrepass,
        },
        tonemapping::{DebandDither, Tonemapping},
    },
    ecs::{entity::EntityHashMap, schedule::ScheduleLabel},
    light::{EnvironmentMapLight, ShadowFilteringMethod},
    pbr::{
        AtmosphereSettings, ScreenSpaceTransmission,
        SpecializedMaterialPipelineCache,
        SpecializedPrepassMaterialPipelineCache, ViewKeyPrepassCache,
    },
    post_process::bloom::Bloom,
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        camera::{CameraRenderGraph, ExtractedCamera, MipBias, TemporalJitter},
        render_resource::{
            CachedRenderPipelineId, PipelineCache, PipelineDescriptor,
            TextureFormat,
        },
        sync_world::RenderEntity,
        view::{
            ColorGrading, ExtractedView, NoIndirectDrawing, RetainedViewEntity,
        },
    },
    ui_render::UiCameraView,
};
use typed_builder::TypedBuilder;

/// Preparation should specialize the real visible draws without submitting them twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ScheduleLabel)]
struct PrepareOnly;

/// The camera features that change together when switching between temporal and multisampled views.
#[derive(Clone, Copy, PartialEq, Eq, TypedBuilder)]
struct Mode {
    samples: Msaa,
    hdr: bool,
    temporal: bool,
    #[builder(default)]
    shadows: Option<ShadowFilteringMethod>,
}

impl PrepareOnly {
    /// Mirror the real mesh selection and camera features into one extraction only.
    /// A small output-less target lets Bevy queue the requested variants at normal priority.
    fn spawn(world: &mut World, source: Entity, order: isize) -> Entity {
        let id = world.spawn_empty().id();
        world.entity_mut(source).clone_with_opt_in(id, |builder| {
            builder.without_required_components(|b| {
                b.allow::<(
                    Camera3d,
                    Camera,
                    Projection,
                    GlobalTransform,
                    VisibleEntities,
                    bevy::camera::primitives::Frustum,
                    RenderLayers,
                    CameraEnvironment,
                    CompositingSpace,
                    Hdr,
                    Msaa,
                    NoIndirectDrawing,
                    ColorGrading,
                )>();
                b.allow::<(
                    DepthPrepass,
                    NormalPrepass,
                    MotionVectorPrepass,
                    NoBackgroundMotionVectors,
                    TemporalAntiAliasing,
                    TemporalJitter,
                    MipBias,
                    Smaa,
                    Tonemapping,
                    DebandDither,
                    ShadowFilteringMethod,
                    ScreenSpaceTransmission,
                )>();
                // Reuse the generated map itself. Starting another probe here would
                // leave the preview without the live view's ENVIRONMENT_MAP shader key.
                b.allow::<(
                    Bloom,
                    AtmosphereSettings,
                    EnvironmentMapLight,
                    ClassicView,
                    LightShafts,
                    WaterCaustics,
                    ScreenSpaceOcclusion,
                )>();
            });
        });
        let size = UVec2::splat(32);
        let mut view = world.entity_mut(id);
        // This view exists only after light assignment. No light clusters or
        // cascades were computed for it and it never runs the lighting pass.
        view.remove::<bevy::light::cluster::Clusters>();
        view.insert((
            CameraRenderGraph::new(PrepareOnly),
            RenderTarget::None { size },
        ));
        let mut camera = view.get_mut::<Camera>().expect("copied camera");
        camera.order = order;
        camera.output_mode = CameraOutputMode::Skip;
        camera.clear_color = ClearColorConfig::None;
        camera.viewport = None;
        if let Some(info) = &mut camera.computed.target_info {
            info.physical_size = size;
        }
        id
    }
}

/// Track the actual visible material variants as well as newly queued render passes.
struct Preview {
    requested: Mode,
    first: usize,
    waiting: HashSet<CachedRenderPipelineId>,
}

impl Preview {
    /// Capture the preview's dependencies before Bevy retires its one-frame
    /// phases. A reused material may still be compiling for another camera.
    fn collect(
        &mut self,
        view: RetainedViewEntity,
        render: &World,
        shaders: &Assets<Shader>,
    ) {
        if let Some(items) = render
            .get_resource::<SpecializedMaterialPipelineCache>()
            .and_then(|variants| variants.get(&view))
        {
            self.waiting.extend(items.values().copied());
        }
        if let Some(items) = render
            .get_resource::<SpecializedPrepassMaterialPipelineCache>()
            .and_then(|variants| variants.get(&view))
        {
            self.waiting.extend(items.values().map(|(_, id, _)| *id));
        }
        // Camera effects have independent pipeline caches. Only include new render
        // passes with loaded shaders, never unrelated shader-load retries or compute jobs.
        let cache = render.resource::<PipelineCache>();
        for (index, pipeline) in cache.pipelines().enumerate().skip(self.first)
        {
            if let PipelineDescriptor::RenderPipelineDescriptor(desc) =
                &pipeline.descriptor
                && shaders.contains(&desc.vertex.shader)
                && desc
                    .fragment
                    .as_ref()
                    .is_none_or(|f| shaders.contains(&f.shader))
            {
                self.waiting.insert(CachedRenderPipelineId::new(index));
            }
        }
    }
}

/// A camera keeps its last complete layout until its preview finishes compiling.
struct Transition {
    active: Mode,
    // ExtractedView is removed while a camera sleeps. Only keep the last
    // format, not its render textures, for a cold switch on reactivation.
    format: TextureFormat,
    pending: Option<Preview>,
}

/// Render-world overrides last for one extraction. They never change the settings,
/// component events, or user-managed attachments of the gameplay camera.
#[derive(Resource, Default)]
struct LiveViews(EntityHashMap<(Mode, TextureFormat)>);

impl LiveViews {
    /// Keep the previous layout for the world and its UI while retaining the
    /// current transforms, visibility, exposure, viewports and output textures.
    fn apply(
        active: Res<'_, Self>,
        mut cameras: Query<
            '_,
            '_,
            (
                &mut ExtractedCamera,
                &mut Msaa,
                Has<TemporalAntiAliasing>,
                Option<&UiCameraView>,
            ),
        >,
        mut views: Query<'_, '_, &mut ExtractedView>,
        mut commands: Commands<'_, '_>,
    ) {
        for (&id, &(mode, format)) in &active.0 {
            let Ok((mut camera, mut msaa, temporal, ui)) = cameras.get_mut(id)
            else {
                continue;
            };
            msaa.set_if_neq(mode.samples);
            if camera.hdr != mode.hdr {
                camera.hdr = mode.hdr;
                for view in [Some(id), ui.map(|u| u.0)].into_iter().flatten() {
                    if let Ok(mut view) = views.get_mut(view) {
                        view.target_format = format;
                    }
                }
            }
            let mut view = commands.entity(id);
            // TAA changes the prepass and material key along with the sample count.
            if mode.temporal != temporal {
                if mode.temporal {
                    view.insert((
                        TemporalAntiAliasing::default(),
                        NoBackgroundMotionVectors,
                    ));
                } else {
                    view.remove::<(
                        TemporalAntiAliasing,
                        NoBackgroundMotionVectors,
                        TemporalJitter,
                        MipBias,
                        MotionVectorPrepass,
                    )>();
                }
            }
            if let Some(filter) = mode.shadows {
                view.insert(filter);
            } else {
                view.remove::<ShadowFilteringMethod>();
            }
        }
    }
}

impl Transition {
    /// The most recent request wins, including a return to the currently displayed mode.
    fn update(&mut self, desired: Mode, cache: &PipelineCache) -> bool {
        if let Some(pending) = &mut self.pending {
            // Retain only unfinished variants. Never block the render thread.
            pending
                .waiting
                .retain(|id| cache.get_render_pipeline(*id).is_none());
            if pending.requested == desired {
                if pending.waiting.is_empty() {
                    self.active = desired;
                    self.pending = None;
                }
                return false;
            }
        }
        if desired == self.active {
            self.pending = None;
            return false;
        }
        self.pending = Some(Preview {
            requested: desired,
            first: cache.pipelines().count(),
            waiting: HashSet::default(),
        });
        true
    }
}

type WorldCameras = QueryState<
    (
        Entity,
        &'static Camera,
        &'static Msaa,
        Has<Hdr>,
        Option<&'static mut TemporalAntiAliasing>,
        Option<&'static ShadowFilteringMethod>,
        &'static RenderEntity,
    ),
    (With<Camera3d>, With<CameraEnvironment>),
>;

/// The extraction boundary owns the camera states, including the IDs of the
/// short-lived views whose pipeline selections are available on the next frame.
pub(super) struct ViewSwitch {
    cameras: WorldCameras,
    views: EntityHashMap<Transition>,
    previews: Vec<(Entity, Entity)>,
}

impl ViewSwitch {
    /// Surround Bevy's own extraction so the temporary view never participates in
    /// gameplay, visibility, UI selection or the following main-world frame.
    pub(super) fn register(app: &mut App) {
        let mut switches = Self {
            cameras: app.world_mut().query_filtered(),
            views: EntityHashMap::default(),
            previews: Vec::new(),
        };
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        let Some(mut extract) = render.take_extract() else {
            return;
        };
        render
            .init_schedule(PrepareOnly)
            .init_resource::<LiveViews>()
            .add_systems(
                Render,
                LiveViews::apply
                .after(RenderSystems::ExtractCommands)
                // Both material and prepass keys are chosen in PrepareAssets.
                // Applying later can pair an MSAA pipeline with TAA attachments.
                .before(RenderSystems::PrepareAssets)
                .run_if(|active: Res<'_, LiveViews>| !active.0.is_empty()),
            );
        render.set_extract(move |main, render| {
            switches.collect(main, render);
            render.resource_scope(|render, mut active: Mut<'_, LiveViews>| {
                switches.stage(main, render, &mut active);
            });
            for (index, (owner, id)) in switches.previews.iter_mut().enumerate()
            {
                *id = PrepareOnly::spawn(
                    main,
                    *owner,
                    isize::MIN + index as isize,
                );
            }
            extract(main, render);
            for &(_, id) in &switches.previews {
                main.despawn(id);
            }
        });
    }

    /// Retire one-frame views after the render thread has prepared them. Bevy
    /// prunes material caches itself but retains prepass keys by view ID.
    fn collect(&mut self, main: &World, render: &mut World) {
        for (owner, id) in self.previews.drain(..) {
            let key = RetainedViewEntity::new(id.into(), None, 0);
            if let Some(mut keys) =
                render.get_resource_mut::<ViewKeyPrepassCache>()
            {
                keys.remove(&key);
            }
            if let Some(pending) =
                self.views.get_mut(&owner).and_then(|v| v.pending.as_mut())
                && render.contains_resource::<PipelineCache>()
            {
                pending.collect(key, render, main.resource::<Assets<Shader>>());
            }
        }
        self.views
            .retain(|id, _| self.cameras.get(main, *id).is_ok());
    }

    /// Hold only the affected cameras and reset TAA on the first displayed
    /// frame. Bevy consumes its original reset flag during preview extraction.
    fn stage(
        &mut self,
        main: &mut World,
        render: &World,
        active: &mut LiveViews,
    ) {
        active.0.clear();
        let Some(cache) = render.get_resource::<PipelineCache>() else {
            return;
        };
        for (id, camera, msaa, hdr, temporal, shadows, entity) in
            self.cameras.iter_mut(main)
        {
            let desired = Mode::builder()
                .samples(*msaa)
                .hdr(hdr)
                .temporal(temporal.is_some())
                .shadows(shadows.copied())
                .build();
            // Only a previously drawn camera has a usable fallback. Initial
            // startup still uses Bevy's normal loading path.
            let view =
                if let Some(last) = render.get::<ExtractedView>(entity.id()) {
                    let view = self.views.entry(id).or_insert(Transition {
                        active: desired,
                        format: last.target_format,
                        pending: None,
                    });
                    view.format = last.target_format;
                    view
                } else if let Some(view) = self.views.get_mut(&id) {
                    view
                } else {
                    continue;
                };
            if !camera.is_active || camera.physical_viewport_size().is_none() {
                view.pending = None;
                continue;
            }
            let previous = view.active;
            if view.update(desired, cache) {
                self.previews.push((id, Entity::PLACEHOLDER));
            }
            if view.active != desired {
                active.0.insert(entity.id(), (view.active, view.format));
            } else if previous != desired
                && let Some(mut taa) = temporal
            {
                taa.reset = true;
            }
        }
    }
}
