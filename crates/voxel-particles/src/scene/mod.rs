//! Binds the current view's sun cascades and water volume to Hanabi fragment draws.
mod draw;

use std::collections::HashMap;

use bevy::{
    core_pipeline::core_3d::{AlphaMask3d, Opaque3d, Transparent3d},
    pbr::{GpuLights, LightMeta, ShadowSamplers, ViewShadowBindings},
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        render_phase::{BinnedPhaseItem, ViewBinnedRenderPhases},
        render_resource::{binding_types::*, *},
        renderer::RenderDevice,
        sync_world::{MainEntity, RenderEntity},
        view::RenderVisibleEntities,
    },
};
use bevy_hanabi::{
    CompiledParticleEffect, EffectSystems, EffectVisibilityClass,
};
use voxel_render::WaterSceneBindings;

use super::Debris;
use draw::SceneDraw;

/// Installs a fourth render bind group for this project's effect shaders.
pub(super) struct ParticleScenePlugin;

impl Plugin for ParticleScenePlugin {
    /// Keeps Hanabi's native batching, particle buffers and indirect draws in all three phases.
    fn build(&self, app: &mut App) {
        app.sub_app_mut(RenderApp)
            .init_resource::<FragmentShaders>()
            .init_resource::<SceneLayout>()
            .init_resource::<draw::ScenePrograms>()
            .add_systems(ExtractSchedule, FragmentShaders::extract)
            .add_systems(
                Render,
                (
                    (
                        Self::remove_stale_draws::<Opaque3d>,
                        Self::remove_stale_draws::<AlphaMask3d>,
                    )
                        .in_set(RenderSystems::Queue)
                        .before(EffectSystems::QueueEffects),
                    (
                        SceneDraw::<Opaque3d>::install_binned,
                        SceneDraw::<AlphaMask3d>::install_binned,
                        SceneDraw::<Transparent3d>::install_sorted,
                    )
                        .in_set(RenderSystems::Queue)
                        .after(EffectSystems::QueueEffects),
                    SceneBindings::prepare
                        .in_set(RenderSystems::PrepareBindGroups)
                        .run_if(resource_exists::<LightMeta>)
                        .run_if(resource_exists::<ShadowSamplers>),
                ),
            );
    }
}

impl ParticleScenePlugin {
    /// Hanabi 0.20 creates temporary draw entities every frame. Bevy retains opaque and
    /// masked bins, so evict departed draw entities before Hanabi queues their replacements.
    fn remove_stale_draws<P: BinnedPhaseItem>(
        mut views: ResMut<'_, ViewBinnedRenderPhases<P>>,
        entities: Query<'_, '_, Entity>,
        mut stale: Local<'_, Vec<MainEntity>>,
    ) {
        for phase in views.0.values_mut() {
            for bin in phase.non_mesh_items.values() {
                stale.extend(bin.entities.iter().filter_map(
                    |(main, render)| {
                        (!entities.contains(*render)).then_some(*main)
                    },
                ));
            }
            for main in stale.drain(..) {
                phase.remove(main);
            }
        }
    }
}

/// Identifies native instances retained by the idle pool, which may represent other live effects in a draw batch.
#[derive(Component, Default)]
pub(super) struct FragmentInstance;

/// Only fragment shaders explicitly configured for this game's particles get the extra bindings.
#[derive(Resource, Default)]
struct FragmentShaders(HashMap<MainEntity, AssetId<Shader>>);

type ParticleInstances<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static CompiledParticleEffect, Has<Debris>),
    With<FragmentInstance>,
>;

impl FragmentShaders {
    /// Hanabi publishes configured shaders after compiling the source modifiers on the main world.
    fn extract(
        effects: Extract<'_, '_, ParticleInstances<'static, 'static>>,
        mut shaders: ResMut<'_, Self>,
    ) {
        shaders.0.clear();
        // Idle pooled instances draw nothing until a live burst claims one.
        if !effects.iter().any(|(.., live)| live) {
            return;
        }
        for (id, effect, _) in &effects {
            if let Some(program) = effect.get_configured_shaders() {
                shaders.0.insert(id.into(), program.render.id());
            }
        }
    }
}

/// Checks only views that can display this particular pending effect.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct SceneReadiness<'w, 's> {
    programs: Res<'w, draw::ScenePrograms>,
    pipelines: Res<'w, PipelineCache>,
    views: Query<'w, 's, &'static RenderVisibleEntities, With<SceneBindings>>,
}

impl SceneReadiness<'_, '_> {
    /// Offscreen bursts still age normally. Visible bursts wait for their scene pipeline before spawning.
    pub(super) fn ready(
        &self,
        id: Entity,
        render: Option<&RenderEntity>,
        effect: Option<&CompiledParticleEffect>,
    ) -> bool {
        let Some(shader) = effect
            .filter(|effect| effect.is_ready())
            .and_then(CompiledParticleEffect::get_configured_shaders)
        else {
            return false;
        };
        if let Some(render) = render
            && self.views.iter().any(|visible| {
                visible
                    .get::<EffectVisibilityClass>()
                    .is_some_and(|effects| {
                        effects.entity_pair_is_visible(render.id(), id.into())
                    })
            })
        {
            return self.programs.ready(shader.render.id(), &self.pipelines);
        }
        true
    }
}

/// Render-only bindings complement Hanabi's existing view, particle and property groups.
#[derive(Resource)]
struct SceneLayout(BindGroupLayoutDescriptor);

impl Default for SceneLayout {
    /// Matches the directional shadow and transparent-water bindings in the effect shaders.
    fn default() -> Self {
        Self(BindGroupLayoutDescriptor::new(
            "voxel particle scene",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::VERTEX_FRAGMENT,
                (
                    (0, uniform_buffer::<GpuLights>(true)),
                    (1, texture_2d_array(TextureSampleType::Depth)),
                    (2, sampler(SamplerBindingType::Comparison)),
                    (3, storage_buffer_read_only_sized(false, None)),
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
        ))
    }
}

/// Bind groups follow the actual GPU resources, including atlas reallocations and new worlds.
#[derive(Component)]
struct SceneBindings {
    group: BindGroup,
    inputs: (
        BufferId,
        TextureViewId,
        SamplerId,
        BufferId,
        BufferId,
        TextureViewId,
        TextureViewId,
    ),
}

type ShadowViews<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static ViewShadowBindings>,
        Option<&'static SceneBindings>,
    ),
    Or<(With<ViewShadowBindings>, With<SceneBindings>)>,
>;

impl SceneBindings {
    /// Reuses the native light uniform, shadow atlas and water buffers without staging or copying.
    fn prepare(
        mut commands: Commands<'_, '_>,
        views: ShadowViews<'_, '_>,
        sources: SceneSources<'_>,
        water: WaterSceneBindings<'_>,
    ) {
        let light_data = &sources.lights.view_gpu_lights;
        let resources = light_data
            .buffer()
            .zip(light_data.binding())
            .zip(water.bindings())
            .filter(|_| !sources.shaders.0.is_empty());
        let shadow_sampler =
            &sources.samplers.directional_light_comparison_sampler;
        for (entity, shadow, existing) in &views {
            let (Some(shadow), Some(((lights, binding), water))) =
                (shadow, &resources)
            else {
                if existing.is_some() {
                    commands.entity(entity).remove::<Self>();
                }
                continue;
            };
            let map = &shadow.directional_light_depth_texture_view;
            let inputs = (
                lights.id(),
                map.id(),
                shadow_sampler.id(),
                water.scene.id(),
                water.sky.id(),
                water.biome.texture_view.id(),
                // A palette replacement must invalidate the cached scene bindings.
                water.palette.texture_view.id(),
            );
            if existing.is_some_and(|existing| existing.inputs == inputs) {
                continue;
            }
            let group = sources.device.create_bind_group(
                "voxel particle scene",
                &sources.cache.get_bind_group_layout(&sources.layout.0),
                &BindGroupEntries::with_indices((
                    (0, binding.clone()),
                    (1, map),
                    (2, shadow_sampler),
                    (3, water.scene.as_entire_binding()),
                    (105, &water.biome.texture_view),
                    (106, &water.palette.texture_view),
                    (111, water.sky.as_entire_binding()),
                )),
            );
            commands.entity(entity).insert(Self { group, inputs });
        }
    }
}

/// Per-frame scene resources shared by the cameras that actually draw fragments.
#[derive(bevy::ecs::system::SystemParam)]
struct SceneSources<'w> {
    shaders: Res<'w, FragmentShaders>,
    lights: Res<'w, LightMeta>,
    samplers: Res<'w, ShadowSamplers>,
    device: Res<'w, RenderDevice>,
    layout: Res<'w, SceneLayout>,
    cache: Res<'w, PipelineCache>,
}
