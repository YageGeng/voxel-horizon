//! Aggregated streaming statistics and their periodic log line.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use typed_builder::TypedBuilder;

use crate::{ChunkData, GenTask};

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
