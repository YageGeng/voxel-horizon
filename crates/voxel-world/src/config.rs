//! Streaming settings.

use bevy::prelude::Resource;
use typed_builder::TypedBuilder;

/// How far and how fast chunks stream.
#[derive(Clone, Debug, Resource, TypedBuilder)]
pub struct StreamingConfig {
    /// Horizontal radius, in chunks, of meshed terrain.
    ///
    /// ponytail: 8, not the spec's 12 — at 12 the 56-byte standard
    /// vertex layout peaks near 3.5 GB of VRAM and can exhaust 8 GB
    /// GPUs. Pack vertices into a custom format to afford 12+.
    #[builder(default = 8)]
    pub radius: i32,
    /// Extra chunks beyond the data radius kept before unloading.
    #[builder(default = 3)]
    pub unload_margin: i32,
    /// Background tasks allowed at once (generation and meshing each).
    #[builder(default = StreamingConfig::default_in_flight())]
    pub max_in_flight: usize,
    /// Finished meshes swapped in per frame, to avoid frame spikes.
    #[builder(default = 32)]
    pub mesh_swaps_per_frame: usize,
}

impl Default for StreamingConfig {
    fn default() -> Self {
        Self::builder().build()
    }
}

impl StreamingConfig {
    /// Tasks kept queued per async compute worker.
    pub const TASKS_PER_WORKER: usize = 16;

    /// Results are collected once per frame (~16 ms) while a chunk task
    /// takes ~0.5 ms, so each worker needs a deep queue to stay busy between
    /// collections; 16 per worker keeps them fed without queuing far-away
    /// work the player may walk away from.
    fn default_in_flight() -> usize {
        bevy::tasks::AsyncComputeTaskPool::try_get().map_or(64, |pool| {
            pool.thread_num().max(1) * StreamingConfig::TASKS_PER_WORKER
        })
    }
}
