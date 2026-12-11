//! Extends only Hanabi's voxel draw pipelines while delegating every indirect draw to Hanabi.
use std::collections::HashMap;

use bevy::{
    core_pipeline::core_3d::{AlphaMask3d, Opaque3d, Transparent3d},
    pbr::{
        MAX_CASCADES_PER_LIGHT, MAX_DIRECTIONAL_LIGHTS, MAX_RECT_LIGHTS,
        ViewLightsUniformOffset,
    },
    prelude::*,
    render::{
        render_phase::{
            BinnedPhaseItem, CachedRenderPipelinePhaseItem, Draw, DrawError,
            DrawFunctionId, DrawFunctions, PhaseItem, TrackedRenderPass,
            ViewBinnedRenderPhases, ViewSortedRenderPhases,
        },
        render_resource::{
            CachedPipelineState, CachedRenderPipelineId, PipelineCache,
        },
        sync_world::MainEntity,
    },
    shader::ShaderDefVal,
};

use super::{FragmentShaders, SceneBindings, SceneLayout};

/// Hanabi 0.20 does not expose a scene bind group hook. Its registered draw implementation
/// still owns mesh selection, dynamic offsets, dispatch buffers and the actual draw command.
pub(super) struct SceneDraw<P: PhaseItem> {
    native: Box<dyn Draw<P>>,
}

/// Changes only the pipeline handed to Hanabi; phase order and entity identity remain intact.
pub(super) trait ScenePhase: CachedRenderPipelinePhaseItem {
    /// Rebuilds the temporary draw argument with its scene-aware pipeline.
    fn with_scene_pipeline(&self, pipeline: CachedRenderPipelineId) -> Self;
}

/// The opaque and alpha-mask phase types use the same Bevy binned-phase record.
macro_rules! binned_scene_phase {
    ($phase:ty) => {
        impl ScenePhase for $phase {
            /// Preserves the binned phase's keys and draw range.
            fn with_scene_pipeline(
                &self,
                pipeline: CachedRenderPipelineId,
            ) -> Self {
                let mut key = self.batch_set_key.clone();
                key.pipeline = pipeline;
                Self::new(
                    key,
                    self.bin_key.clone(),
                    self.representative_entity,
                    self.batch_range.clone(),
                    self.extra_index.clone(),
                )
            }
        }
        impl SceneDraw<$phase> {
            /// Identifies Hanabi through an actual voxel draw before decorating its registered function once.
            pub(super) fn install_binned(
                phases: Res<'_, ViewBinnedRenderPhases<$phase>>,
                functions: Res<'_, DrawFunctions<$phase>>,
                shaders: Res<'_, FragmentShaders>,
                state: QueueScene<'_>,
                mut installed: Local<'_, bool>,
            ) {
                if shaders.0.is_empty() {
                    return;
                }
                let items = phases
                    .0
                    .values()
                    .flat_map(|phase| &phase.non_mesh_items)
                    .filter_map(|((key, _), bin)| {
                        Some((
                            *bin.entities.keys().next()?,
                            key.pipeline,
                            key.draw_function,
                        ))
                    });
                Self::queue(items, &functions, &shaders, state, &mut installed);
            }
        }
    };
}

binned_scene_phase!(Opaque3d);
binned_scene_phase!(AlphaMask3d);

impl ScenePhase for Transparent3d {
    /// Retains Bevy's existing transparent sort key and batching information.
    fn with_scene_pipeline(&self, pipeline: CachedRenderPipelineId) -> Self {
        Self {
            sorting_info: self.sorting_info,
            distance: self.distance,
            pipeline,
            entity: self.entity,
            draw_function: self.draw_function,
            batch_range: self.batch_range.clone(),
            extra_index: self.extra_index.clone(),
            indexed: self.indexed,
        }
    }
}

impl SceneDraw<Transparent3d> {
    /// Finds the first transparent voxel effect without altering any sorted items.
    pub(super) fn install_sorted(
        phases: Res<'_, ViewSortedRenderPhases<Transparent3d>>,
        functions: Res<'_, DrawFunctions<Transparent3d>>,
        shaders: Res<'_, FragmentShaders>,
        state: QueueScene<'_>,
        mut installed: Local<'_, bool>,
    ) {
        if shaders.0.is_empty() {
            return;
        }
        let items = phases
            .0
            .values()
            .flat_map(|phase| {
                phase.transient_items.iter().filter_map(|key| {
                    // Hanabi queues transient effects; resident transparent terrain can have thousands of items.
                    shaders
                        .0
                        .contains_key(&key.1)
                        .then(|| phase.items.get(key))
                        .flatten()
                })
            })
            .map(|item| (item.entity.1, item.pipeline, item.draw_function));
        Self::queue(items, &functions, &shaders, state, &mut installed);
    }
}

/// Scene-aware pipeline per native Hanabi specialization; shared across all cameras and draw phases.
#[derive(Default, Resource)]
pub(super) struct ScenePrograms {
    variants: HashMap<CachedRenderPipelineId, CachedRenderPipelineId>,
    shaders: HashMap<AssetId<Shader>, Vec<CachedRenderPipelineId>>,
}

impl ScenePrograms {
    /// A one-shot must survive creation of all view variants that currently draw its shader.
    pub(super) fn ready(
        &self,
        shader: AssetId<Shader>,
        cache: &PipelineCache,
    ) -> bool {
        self.shaders.get(&shader).is_some_and(|variants| {
            variants
                .iter()
                .all(|&id| cache.get_render_pipeline(id).is_some())
        })
    }
}

/// Shared specialization state used only while queueing a camera's visible effect batches.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct QueueScene<'w> {
    cache: ResMut<'w, PipelineCache>,
    programs: ResMut<'w, ScenePrograms>,
    layout: Res<'w, SceneLayout>,
}

impl<P: ScenePhase> SceneDraw<P> {
    /// Queues the scene variant in the same frame as Hanabi's pipeline and decorates only its registered draw function.
    fn queue(
        items: impl Iterator<
            Item = (MainEntity, CachedRenderPipelineId, DrawFunctionId),
        >,
        functions: &DrawFunctions<P>,
        shaders: &FragmentShaders,
        mut state: QueueScene<'_>,
        installed: &mut bool,
    ) {
        for (emitter, original, draw) in items {
            let Some(&shader) = shaders.0.get(&emitter) else {
                continue;
            };
            if !*installed {
                let slot = draw.0 as usize;
                let mut registry = functions.write();
                let native = registry.draw_functions.remove(slot);
                registry
                    .draw_functions
                    .insert(slot, Box::new(Self { native }));
                *installed = true;
            }
            if state.programs.variants.contains_key(&original) {
                continue;
            }
            // Bevy's descriptor accessor requires the queue to have accepted a newly specialized ID.
            if matches!(
                state.cache.get_render_pipeline_state(original),
                CachedPipelineState::Queued
            ) {
                state.cache.process_queue();
            }
            let mut variant =
                state.cache.get_render_pipeline_descriptor(original).clone();
            variant.label = Some("voxel scene particles".into());
            variant.layout.push(state.layout.0.clone());
            let defines = [
                ShaderDefVal::from("VOXEL_PARTICLE_SCENE"),
                ShaderDefVal::UInt(
                    "MAX_RECT_LIGHTS".into(),
                    MAX_RECT_LIGHTS as u32,
                ),
                ShaderDefVal::UInt(
                    "MAX_DIRECTIONAL_LIGHTS".into(),
                    MAX_DIRECTIONAL_LIGHTS as u32,
                ),
                ShaderDefVal::UInt(
                    "MAX_CASCADES_PER_LIGHT".into(),
                    MAX_CASCADES_PER_LIGHT as u32,
                ),
                ShaderDefVal::UInt("MATERIAL_BIND_GROUP".into(), 3),
                ShaderDefVal::UInt("WATER_SCENE_BINDING".into(), 3),
            ];
            variant.vertex.shader_defs.extend_from_slice(&defines);
            if let Some(fragment) = &mut variant.fragment {
                fragment.shader_defs.extend_from_slice(&defines);
            }
            let pipeline = state.cache.queue_render_pipeline(variant);
            state.programs.variants.insert(original, pipeline);
            state
                .programs
                .shaders
                .entry(shader)
                .or_default()
                .push(pipeline);
        }
    }
}

impl<P: ScenePhase> Draw<P> for SceneDraw<P> {
    /// Gives the original draw function its normal per-view preparation.
    fn prepare(&mut self, world: &World) {
        self.native.prepare(world);
    }

    /// Binds native scene resources to slot three and calls Hanabi with the specialized pipeline.
    fn draw<'w>(
        &mut self,
        world: &'w World,
        pass: &mut TrackedRenderPass<'w>,
        view: Entity,
        item: &P,
    ) -> Result<(), DrawError> {
        let (Some(bindings), Some(lights)) = (
            world.get::<SceneBindings>(view),
            world.get::<ViewLightsUniformOffset>(view),
        ) else {
            return self.native.draw(world, pass, view, item);
        };
        let Some(&pipeline) = world
            .resource::<ScenePrograms>()
            .variants
            .get(&item.cached_pipeline())
        else {
            return self.native.draw(world, pass, view, item);
        };
        if world
            .resource::<PipelineCache>()
            .get_render_pipeline(pipeline)
            .is_none()
        {
            // Leave a pending one-shot unexposed until this camera can render its actual material.
            return Ok(());
        }
        pass.set_bind_group(3, &bindings.group, &[lights.offset]);
        self.native
            .draw(world, pass, view, &item.with_scene_pipeline(pipeline))
    }
}
