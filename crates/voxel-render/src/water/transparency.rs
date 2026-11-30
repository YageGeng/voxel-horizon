//! Places underwater attenuation between all background producers and Bevy's transparent pass.

use std::any::TypeId;

use bevy::app::SubApp;
use bevy::core_pipeline::{
    Core3dSystems, core_3d::main_transparent_pass_3d, schedule::Core3d,
};
use bevy::ecs::schedule::{
    FlattenedDependencies, NodeId, ScheduleBuildError, ScheduleBuildPass,
    ScheduleGraph, SystemKey, SystemSetKey,
    graph::{DiGraph, Direction},
};
use bevy::ecs::system::IntoSystem;
use bevy::platform::hash::FixedHasher;
use bevy::prelude::*;
use bevy::render::GpuResourceAppExt;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    Buffer, BufferInitDescriptor, BufferUsages,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::storage::GpuShaderBuffer;
use indexmap::IndexSet;

use super::{CameraEnvironment, pipeline::WaterPipeline, scene::WaterScene};

/// Inherits the native transparent pass's predecessors when Bevy builds its render schedule.
#[derive(Clone, Copy, Debug)]
pub(super) struct WaterPassOrder {
    attenuation: TypeId,
    transparent: TypeId,
}

impl WaterPassOrder {
    /// Keeps Bevy's sorted draws, viewport, depth, MSAA and OIT resolve in their original pass.
    pub(super) fn register(render: &mut SubApp) {
        let attenuation =
            WaterPipeline::draw.pipe(WaterSwitch::select_for_view::<true>);
        let order = Self {
            attenuation: attenuation.system_type_id(),
            transparent: main_transparent_pass_3d.system_type_id(),
        };
        render.init_gpu_resource::<WaterSwitch>();
        render.add_systems(
            Core3d,
            (
                attenuation.before(main_transparent_pass_3d),
                WaterSwitch::select_for_view::<false>
                    .after(main_transparent_pass_3d),
            )
                .in_set(Core3dSystems::MainPass),
        );
        render.edit_schedule(Core3d, |schedule| {
            schedule.add_build_pass(order);
        });
    }
}

impl ScheduleBuildPass for WaterPassOrder {
    type EdgeOptions = ();

    /// The complete set of transparent-pass predecessors is known only after flattening.
    fn add_dependency(&mut self, _: NodeId, _: NodeId, _: Option<&()>) {}

    /// Preserves the engine's normal flattening of render system sets.
    fn collapse_set(
        &mut self,
        _: SystemSetKey,
        _: &IndexSet<SystemKey, FixedHasher>,
        _: &DiGraph<NodeId>,
    ) -> impl Iterator<Item = (NodeId, NodeId)> {
        std::iter::empty()
    }

    /// Includes the private atmospheric sky system without depending on its name or registration order.
    fn build(
        &mut self,
        _: &mut World,
        graph: &mut ScheduleGraph,
        mut dependencies: FlattenedDependencies<'_>,
    ) -> Result<(), ScheduleBuildError> {
        let [Some(water), Some(transparent)] =
            [self.attenuation, self.transparent].map(|id| {
                graph.systems.iter().find_map(|(key, system, _)| {
                    (system.system_type() == id).then_some(key)
                })
            })
        else {
            tracing::warn!(
                "could not order underwater attenuation in the 3D schedule"
            );
            return Ok(());
        };
        let backgrounds: Vec<_> = dependencies
            .neighbors_directed(transparent, Direction::Incoming)
            .filter(|&key| key != water)
            .collect();
        for background in backgrounds {
            dependencies.add_edge(background, water);
        }
        Ok(())
    }
}

/// Copies a view flag in render command order so cameras can share the same material.
#[derive(Resource)]
struct WaterSwitch(Buffer);

impl FromWorld for WaterSwitch {
    /// Allocates a constant source shared by all submerged views.
    fn from_world(world: &mut World) -> Self {
        Self(world.resource::<RenderDevice>().create_buffer_with_data(
            &BufferInitDescriptor {
                label: Some("submerged view flag"),
                contents: &1_u32.to_le_bytes(),
                usage: BufferUsages::COPY_SRC,
            },
        ))
    }
}

impl WaterSwitch {
    /// Brackets submerged transparent geometry with GPU writes in this camera's command stream.
    fn select_for_view<const SUBMERGED: bool>(
        view: ViewQuery<'_, '_, Option<&'static CameraEnvironment>>,
        scene: Option<Res<'_, WaterScene>>,
        buffers: Res<'_, RenderAssets<GpuShaderBuffer>>,
        switch: Res<'_, Self>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        if view.into_inner().is_some_and(|env| env.underwater)
            && let Some(buffer) =
                scene.as_deref().and_then(|s| buffers.get(&s.0))
        {
            if SUBMERGED {
                ctx.command_encoder().copy_buffer_to_buffer(
                    &switch.0,
                    0,
                    &buffer.buffer,
                    0,
                    4,
                );
            } else {
                ctx.command_encoder()
                    .clear_buffer(&buffer.buffer, 0, Some(4));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sky pass registered after water still has a strict dependency before attenuation.
    #[test]
    fn late_background_pass_precedes_attenuation() {
        let mut render = SubApp::new();
        render.add_schedule(Core3d::base_schedule());
        WaterPassOrder::register(&mut render);
        let sky = || {};
        render.add_systems(
            Core3d,
            (
                sky.before(main_transparent_pass_3d),
                main_transparent_pass_3d.in_set(Core3dSystems::MainPass),
            ),
        );

        render
            .world_mut()
            .schedule_scope(Core3d, |world, schedule| {
                let metadata = schedule.initialize(world).unwrap().unwrap();
                let key = |id| {
                    schedule
                        .systems()
                        .unwrap()
                        .find_map(|(key, system)| {
                            (system.system_type() == id).then_some(key)
                        })
                        .unwrap()
                };
                let attenuation = WaterPipeline::draw
                    .pipe(WaterSwitch::select_for_view::<true>);
                assert!(metadata.edges_added_by_build_passes.contains(&(
                    key(sky.system_type_id()),
                    key(attenuation.system_type_id()),
                )));
            });
    }
}
