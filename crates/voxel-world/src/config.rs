//! Streaming settings.

use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_assets::Generator;
use voxel_chunk::Chunk;
use voxel_render::{BorderFog, FogSettings};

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

impl From<&StreamingConfig> for BorderFog {
    /// Fades terrain out inside the meshed circle. Chunks mesh within `radius` of the anchor
    /// chunk, and the camera may stand anywhere in that chunk, so terrain reaches at least
    /// `radius - sqrt(2)` chunks in every direction.
    fn from(config: &StreamingConfig) -> Self {
        let end = (config.radius as f32 - StreamingConfig::FOG_MARGIN)
            * Chunk::SIZE as f32;
        Self {
            start: end * StreamingConfig::FOG_START,
            end,
        }
    }
}

impl StreamingConfig {
    /// Chunks between the end of the border fog and the meshed radius.
    const FOG_MARGIN: f32 = 1.5;
    /// Where the border fog starts, as a fraction of where it ends.
    const FOG_START: f32 = 0.6;

    /// The fog settings of a world streamed with this config whose sea, if any, lies at
    /// `sea_level`.
    #[must_use]
    pub(crate) fn fog_settings(&self, sea_level: Option<i32>) -> FogSettings {
        FogSettings {
            border: BorderFog::from(self),
            sea_level: sea_level.map(|y| y as f32),
        }
    }

    /// Publishes the meshed radius and the world's sea level to the fog when either changes.
    pub(crate) fn publish_fog(
        config: Res<'_, Self>,
        generator: Option<Res<'_, Generator>>,
        mut settings: ResMut<'_, FogSettings>,
    ) {
        let new_world = generator.as_ref().is_some_and(|g| g.is_changed());
        if !config.is_changed() && !new_world {
            return;
        }
        let sea_level = generator.and_then(|g| g.0.config().sea_level);
        let fog = config.fog_settings(sea_level);
        if settings.set_if_neq(fog) {
            tracing::info!(
                "terrain fades out from {:.0} to {:.0} blocks at radius {}, sea level {:?}",
                fog.border.start,
                fog.border.end,
                config.radius,
                fog.sea_level
            );
        }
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

    /// The fog settings follow the radius, with no sea until a generator gives one; frames
    /// without changes leave them alone.
    #[test]
    fn publish_fog_follows_the_radius() {
        let mut world = World::new();
        world.init_resource::<StreamingConfig>();
        world.init_resource::<FogSettings>();
        let mut schedule = Schedule::default();
        schedule.add_systems(StreamingConfig::publish_fog);
        schedule.run(&mut world);
        let far = StreamingConfig::default().fog_settings(None);
        assert_eq!(*world.resource::<FogSettings>(), far);
        world.resource_mut::<StreamingConfig>().radius = 4;
        schedule.run(&mut world);
        let near = StreamingConfig::builder()
            .radius(4)
            .build()
            .fog_settings(None);
        assert_eq!(*world.resource::<FogSettings>(), near);
        // An idle frame keeps settings written behind the system's back.
        *world.resource_mut::<FogSettings>() = far;
        schedule.run(&mut world);
        assert_eq!(*world.resource::<FogSettings>(), far);
    }

    /// The world's sea level reaches the fog in blocks.
    #[test]
    fn fog_settings_carry_the_sea_level() {
        let settings = StreamingConfig::default().fog_settings(Some(48));
        assert_eq!(settings.sea_level, Some(48.0));
        assert_eq!(
            settings.border,
            BorderFog::from(&StreamingConfig::default())
        );
    }

    /// Border fog ends inside the terrain the camera can see from anywhere in its anchor
    /// chunk, at the smallest and largest render distances, and starts before it ends.
    #[test]
    fn border_fog_ends_inside_the_meshed_circle() {
        for radius in [4, 12, 16] {
            let fog = BorderFog::from(
                &StreamingConfig::builder().radius(radius).build(),
            );
            let reach =
                (radius as f32 - std::f32::consts::SQRT_2) * Chunk::SIZE as f32;
            assert!(fog.end < reach, "radius {radius}: {fog:?}");
            assert!(0. < fog.start && fog.start < fog.end);
        }
    }
}
