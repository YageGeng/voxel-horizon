//! Streaming diagnostics for client meshes.

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{MeshTask, eye::RenderAnchor};
use voxel_world::{
    ChunkCoord, ChunkData, GenTask, NeedsMesh, StreamingConfig, StreamingStats,
};

/// A new dirty mark on an in-flight chunk requests a replacement for its current job.
type PendingMesh = (With<ChunkData>, With<NeedsMesh>);

/// Live streaming counters for diagnostics. Queries are evaluated only when sampled.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub struct StreamingQueues<'w, 's> {
    stats: Res<'w, StreamingStats>,
    config: Res<'w, StreamingConfig>,
    anchor: RenderAnchor<'w, 's>,
    loaded: Query<'w, 's, (), With<ChunkData>>,
    generating: Query<'w, 's, (), With<GenTask>>,
    pending: Query<'w, 's, &'static ChunkCoord, PendingMesh>,
    meshing: Query<'w, 's, (), With<MeshTask>>,
}

impl StreamingQueues<'_, '_> {
    /// Counts resident chunks including the data-only border.
    pub fn loaded(&self) -> usize {
        self.loaded.iter().len()
    }

    /// Waiting and in-flight generation jobs.
    pub fn generation(&self) -> (usize, usize) {
        (self.stats.queued, self.generating.iter().len())
    }

    /// Counts mesh requests within the active radius, including those waiting on neighbours.
    pub fn mesh(&self) -> (usize, usize) {
        let queued = self.anchor.chunk().map_or(0, |anchor| {
            self.pending
                .iter()
                .filter(|c| {
                    RenderAnchor::within(anchor, c.0, self.config.radius as f32)
                })
                .count()
        });
        (queued, self.meshing.iter().len())
    }

    /// Logs once when every chunk within the radius has been meshed.
    pub(crate) fn report_initial_load(
        anchor: RenderAnchor<'_, '_>,
        map: Res<'_, voxel_world::ChunkMap>,
        config: Res<'_, voxel_world::StreamingConfig>,
        meshed: Query<'_, '_, (), With<crate::ChunkMeshes>>,
        mut stats: ResMut<'_, StreamingStats>,
    ) {
        if stats.initial_done {
            return;
        }
        let Some(anchor) = anchor.chunk() else {
            return;
        };
        // Count the area's chunks, stopping at the first one not meshed.
        let meshed_count =
            voxel_world::ChunkPlanner::area(anchor, config.radius as f32)
                .try_fold(0_usize, |count, pos| {
                    map.0
                        .get(&pos)
                        .is_some_and(|e| meshed.contains(*e))
                        .then_some(count + 1)
                });
        let Some(count) = meshed_count else {
            return;
        };
        stats.initial_done = true;
        tracing::info!(
            "initial load complete: {} chunks in {} ms, avg gen {:.2} ms, avg mesh {:.2} ms",
            count,
            stats.started.elapsed().as_millis(),
            stats.avg_gen_ms(),
            stats.avg_mesh_ms()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use std::sync::Arc;
    use voxel_block::BlockId;
    use voxel_chunk::{Chunk, ChunkPos};

    /// The data-only border is resident but never counted toward the mesh backlog.
    #[test]
    fn mesh_backlog_ignores_the_data_border_and_unloaded_chunks() {
        let mut world = World::new();
        world.init_resource::<StreamingStats>();
        world.insert_resource(StreamingConfig::builder().radius(1).build());
        world.spawn((voxel_world::StreamingAnchor, GlobalTransform::default()));
        let data = Arc::new(Chunk::Uniform(BlockId::AIR));
        for pos in [IVec3::X, IVec3::new(1, 0, 1)] {
            world.spawn((
                ChunkCoord(ChunkPos(pos)),
                ChunkData(Arc::clone(&data)),
                NeedsMesh,
            ));
        }
        world.spawn((ChunkCoord(ChunkPos(IVec3::ZERO)), NeedsMesh));
        let counters = world
            .run_system_once(|queues: StreamingQueues<'_, '_>| {
                (queues.loaded(), queues.mesh())
            })
            .expect("queue snapshot");
        assert_eq!(counters, (2, (1, 0)));
    }
}
