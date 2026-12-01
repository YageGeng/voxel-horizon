//! Aggregated streaming statistics and their periodic log line.

use std::time::{Duration, Instant};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use typed_builder::TypedBuilder;

use crate::{
    ChunkCoord, ChunkData, ChunkPlanner, GenTask, MeshTask, NeedsMesh,
    StreamingConfig,
};

/// A new dirty mark on an in-flight chunk requests a replacement for its current job.
type PendingMesh = (With<ChunkData>, With<NeedsMesh>);

/// Live streaming counters for diagnostics. Queries are evaluated only when sampled.
#[derive(SystemParam)]
pub struct StreamingQueues<'w, 's> {
    stats: Res<'w, StreamingStats>,
    config: Res<'w, StreamingConfig>,
    planner: Res<'w, ChunkPlanner>,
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
        let queued = self
            .pending
            .iter()
            .filter(|c| self.planner.within(c.0, self.config.radius as f32))
            .count();
        (queued, self.meshing.iter().len())
    }
}

/// Counters and timings since the world started.
#[derive(Debug, Resource, TypedBuilder)]
pub struct StreamingStats {
    /// Chunks generated.
    #[builder(default)]
    pub generated: u64,
    /// Total generation time.
    #[builder(default)]
    pub gen_time: Duration,
    /// Slowest generation.
    #[builder(default)]
    pub gen_max: Duration,
    /// Meshes built.
    #[builder(default)]
    pub meshed: u64,
    /// Total meshing time.
    #[builder(default)]
    pub mesh_time: Duration,
    /// Slowest meshing.
    #[builder(default)]
    pub mesh_max: Duration,
    /// Mesh results dropped because a newer mesh was requested.
    #[builder(default)]
    pub stale_dropped: u64,
    /// Chunks unloaded.
    #[builder(default)]
    pub unloaded: u64,
    /// Chunks waiting to be generated.
    #[builder(default)]
    pub queued: usize,
    /// When the world started streaming.
    #[builder(default = Instant::now())]
    pub started: Instant,
    /// Whether the initial area finished meshing.
    #[builder(default)]
    pub initial_done: bool,
}

impl Default for StreamingStats {
    fn default() -> Self {
        Self::builder().build()
    }
}

impl StreamingStats {
    /// Tasks slower than this are reported individually.
    pub(crate) const SLOW_TASK: Duration = Duration::from_millis(16);

    /// Records one finished generation.
    pub(crate) fn record_gen(&mut self, elapsed: Duration) {
        self.generated += 1;
        self.gen_time += elapsed;
        self.gen_max = self.gen_max.max(elapsed);
    }

    /// Records one finished mesh.
    pub(crate) fn record_mesh(&mut self, elapsed: Duration) {
        self.meshed += 1;
        self.mesh_time += elapsed;
        self.mesh_max = self.mesh_max.max(elapsed);
    }

    /// Average generation time in milliseconds.
    #[must_use]
    pub fn avg_gen_ms(&self) -> f64 {
        Self::avg_ms(self.gen_time, self.generated)
    }

    /// Average meshing time in milliseconds.
    #[must_use]
    pub fn avg_mesh_ms(&self) -> f64 {
        Self::avg_ms(self.mesh_time, self.meshed)
    }
}

impl StreamingStats {
    /// Mean of `total` over `count` samples, in milliseconds.
    pub(crate) fn avg_ms(total: Duration, count: u64) -> f64 {
        if count == 0 {
            0.0
        } else {
            total.as_secs_f64() * 1000.0 / count as f64
        }
    }

    /// Logs a streaming summary every five seconds at debug level.
    pub(crate) fn log(
        time: Res<'_, Time>,
        mut timer: Local<'_, Option<Timer>>,
        stats: Res<'_, StreamingStats>,
        loaded: Query<'_, '_, (), With<ChunkData>>,
        in_flight: Query<'_, '_, (), With<GenTask>>,
    ) {
        let timer = timer.get_or_insert_with(|| {
            Timer::from_seconds(5.0, TimerMode::Repeating)
        });
        if !timer.tick(time.delta()).just_finished() {
            return;
        }
        tracing::debug!(
            "streaming: {} loaded, {} generating, {} queued; gen avg {:.2} ms max {:.2} ms; mesh avg {:.2} ms max {:.2} ms; {} stale meshes dropped; {} unloaded",
            loaded.iter().count(),
            in_flight.iter().count(),
            stats.queued,
            stats.avg_gen_ms(),
            stats.gen_max.as_secs_f64() * 1000.0,
            stats.avg_mesh_ms(),
            stats.mesh_max.as_secs_f64() * 1000.0,
            stats.stale_dropped,
            stats.unloaded
        );
    }

    /// Logs once when every chunk within the radius has been meshed.
    pub(crate) fn report_initial_load(
        planner: Res<'_, crate::ChunkPlanner>,
        map: Res<'_, crate::ChunkMap>,
        config: Res<'_, crate::StreamingConfig>,
        meshed: Query<'_, '_, (), With<crate::ChunkMeshes>>,
        mut stats: ResMut<'_, StreamingStats>,
    ) {
        if stats.initial_done {
            return;
        }
        let Some(anchor) = planner.anchor else {
            return;
        };
        // Count the area's chunks, stopping at the first one not meshed.
        let meshed_count = crate::ChunkPlanner::area(
            anchor,
            config.radius as f32,
        )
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
        world.insert_resource(ChunkPlanner {
            anchor: Some(ChunkPos(IVec3::ZERO)),
            ..default()
        });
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
