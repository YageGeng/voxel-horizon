//! Streaming settings.

use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use typed_builder::TypedBuilder;
use voxel_chunk::Chunk;
use voxel_render::{FogBuffer, TerrainFog};

/// How far and how fast chunks stream.
#[derive(Clone, Debug, Resource, TypedBuilder)]
pub struct StreamingConfig {
    /// Horizontal radius, in chunks, of meshed terrain.
    ///
    /// ponytail: compressed vertices (~27 bytes each with indices)
    /// afford 12 on 8 GB GPUs; farther views need the custom packed
    /// vertex format (step two).
    #[builder(default = 12)]
    pub radius: i32,
    /// Extra chunks beyond the data radius kept before unloading.
    #[builder(default = 3)]
    pub unload_margin: i32,
    /// Background tasks allowed at once (generation and meshing each).
    #[builder(default = StreamingConfig::default_in_flight())]
    pub max_in_flight: usize,
    /// Cached chunks inspected for smaller storage per frame. Zero disables compaction.
    #[builder(default = 8)]
    pub cache_compactions_per_frame: usize,
    /// Finished meshes swapped in per frame, to avoid frame spikes.
    #[builder(default = 32)]
    pub mesh_swaps_per_frame: usize,
}

impl Default for StreamingConfig {
    fn default() -> Self {
        Self::builder().build()
    }
}

impl From<&StreamingConfig> for TerrainFog {
    /// Fades terrain out inside the meshed circle. Chunks mesh within `radius` of the anchor
    /// chunk, and the camera may stand anywhere in that chunk, so terrain reaches at least
    /// `radius - sqrt(2)` chunks in every direction.
    fn from(config: &StreamingConfig) -> Self {
        let end = (config.radius as f32 - StreamingConfig::FOG_MARGIN)
            * Chunk::SIZE as f32;
        Self::builder()
            .border_start(end * StreamingConfig::FOG_START)
            .border_end(end)
            .build()
    }
}

impl StreamingConfig {
    /// Chunks between the end of the border fog and the meshed radius.
    const FOG_MARGIN: f32 = 1.5;
    /// Where the border fog starts, as a fraction of where it ends.
    const FOG_START: f32 = 0.6;

    /// Moves the border fog of every voxel and item material with the meshed radius, and
    /// gives it to the shared fog buffer once it is created. Other frames leave the buffer
    /// alone.
    pub(crate) fn fade_border(
        config: Res<'_, Self>,
        fog_buffer: Res<'_, FogBuffer>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
    ) {
        if !config.is_changed() && !fog_buffer.is_added() {
            return;
        }
        let fog = TerrainFog::from(&*config);
        fog_buffer.set(&mut buffers, fog);
        tracing::info!(
            "terrain fades out from {:.0} to {:.0} blocks at radius {}",
            fog.border_start,
            fog.border_end,
            config.radius
        );
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared fog buffer gets the fog once it exists and again when the radius changes;
    /// frames without changes leave it unmodified.
    #[test]
    fn fade_border_follows_the_radius() {
        let mut world = World::new();
        world.init_resource::<StreamingConfig>();
        world.init_resource::<Assets<ShaderBuffer>>();
        let mut schedule = Schedule::default();
        schedule.add_systems(
            StreamingConfig::fade_border.run_if(resource_exists::<FogBuffer>),
        );
        // Before the buffer exists there is nothing to update.
        schedule.run(&mut world);
        let fog =
            FogBuffer::new(&mut world.resource_mut::<Assets<ShaderBuffer>>());
        let handle = fog.0.clone();
        world.insert_resource(fog);
        let words = |world: &World| {
            world
                .resource::<Assets<ShaderBuffer>>()
                .get(&handle)
                .and_then(|b| b.cast_slice::<f32>().map(<[f32]>::to_vec))
        };
        let written = |fog: TerrainFog| Some(Vec::<f32>::from(fog));
        schedule.run(&mut world);
        let far = TerrainFog::from(&StreamingConfig::default());
        assert_eq!(words(&world), written(far));
        world.resource_mut::<StreamingConfig>().radius = 4;
        schedule.run(&mut world);
        let near =
            TerrainFog::from(&StreamingConfig::builder().radius(4).build());
        assert_eq!(words(&world), written(near));
        // An idle frame keeps a fog written behind the system's back.
        world
            .resource::<FogBuffer>()
            .clone()
            .set(&mut world.resource_mut::<Assets<ShaderBuffer>>(), far);
        schedule.run(&mut world);
        assert_eq!(words(&world), written(far));
    }

    /// Border fog ends inside the terrain the camera can see from anywhere in its anchor
    /// chunk, at the smallest and largest render distances, and starts before it ends.
    #[test]
    fn border_fog_ends_inside_the_meshed_circle() {
        for radius in [4, 12, 16] {
            let fog = TerrainFog::from(
                &StreamingConfig::builder().radius(radius).build(),
            );
            let reach =
                (radius as f32 - std::f32::consts::SQRT_2) * Chunk::SIZE as f32;
            assert!(fog.border_end < reach, "radius {radius}: {fog:?}");
            assert!(0. < fog.border_start && fog.border_start < fog.border_end);
        }
    }
}
