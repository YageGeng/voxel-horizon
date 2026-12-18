//! Terrain border fog tied to the client's view distance.

use bevy::prelude::*;
use voxel_chunk::Chunk;
use voxel_render::{BorderFog, FogSettings};

use voxel_world::{Generator, StreamingConfig};

/// Chunks between the end of the border fog and the meshed radius.
const FOG_MARGIN: f32 = 1.5;
/// Where the border fog starts, as a fraction of where it ends.
const FOG_START: f32 = 0.6;

/// The fully meshed circle used by the opaque cut and by fog while tiles load.
pub(super) fn mesh_distance(config: &StreamingConfig) -> f32 {
    (config.radius as f32 - FOG_MARGIN) * Chunk::SIZE as f32
}

/// Builds the fog settings from the meshed radius and the world's sea level.
fn fog_settings(
    config: &StreamingConfig,
    sea_level: Option<i32>,
) -> FogSettings {
    // The camera can be anywhere in the anchor chunk. End the fog inside the mesh circle
    // even with that offset.
    let end = mesh_distance(config);
    FogSettings {
        border: BorderFog {
            start: end * FOG_START,
            end,
        },
        sea_level: sea_level.map(|y| y as f32),
    }
}

/// Publishes the meshed radius and the world's sea level to the fog when either changes.
pub(crate) fn publish_fog(
    config: Res<'_, StreamingConfig>,
    generator: Option<Res<'_, Generator>>,
    horizon: Option<Res<'_, crate::HorizonCoverage>>,
    mut settings: ResMut<'_, FogSettings>,
) {
    let new_world = generator.as_ref().is_some_and(|g| g.is_changed());
    let base_changed = config.is_changed() || new_world;
    if !base_changed && !horizon.as_ref().is_some_and(|c| c.is_changed()) {
        return;
    }
    let sea_level = generator.and_then(|g| g.config().sea_level);
    let mut fog = fog_settings(&config, sea_level);
    if let Some(coverage) = horizon
        && coverage.distance > fog.border.end
    {
        fog.border.end = coverage.distance;
        fog.border.start = coverage.distance * FOG_START;
    }
    if settings.set_if_neq(fog) && base_changed {
        tracing::info!(
            "terrain fades out from {:.0} to {:.0} blocks at radius {}, sea level {:?}",
            fog.border.start,
            fog.border.end,
            config.radius,
            fog.sea_level
        );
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
        schedule.add_systems(publish_fog);
        schedule.run(&mut world);
        let far = fog_settings(&StreamingConfig::default(), None);
        assert_eq!(*world.resource::<FogSettings>(), far);
        world.resource_mut::<StreamingConfig>().radius = 4;
        schedule.run(&mut world);
        let near =
            fog_settings(&StreamingConfig::builder().radius(4).build(), None);
        assert_eq!(*world.resource::<FogSettings>(), near);
        // An idle frame keeps settings written behind the system's back.
        *world.resource_mut::<FogSettings>() = far;
        schedule.run(&mut world);
        assert_eq!(*world.resource::<FogSettings>(), far);
    }

    /// The world's sea level reaches the fog in blocks.
    #[test]
    fn fog_settings_carry_the_sea_level() {
        let settings = fog_settings(&StreamingConfig::default(), Some(48));
        assert_eq!(settings.sea_level, Some(48.0));
        assert_eq!(
            settings.border,
            fog_settings(&StreamingConfig::default(), None).border
        );
    }

    /// Border fog ends inside the terrain the camera can see from anywhere in its anchor
    /// chunk, at the smallest and largest render distances, and starts before it ends.
    #[test]
    fn border_fog_ends_inside_the_meshed_circle() {
        for radius in [4, 12, 16] {
            let fog = fog_settings(
                &StreamingConfig::builder().radius(radius).build(),
                None,
            )
            .border;
            let reach =
                (radius as f32 - std::f32::consts::SQRT_2) * Chunk::SIZE as f32;
            assert!(fog.end < reach, "radius {radius}: {fog:?}");
            assert!(0. < fog.start && fog.start < fog.end);
        }
    }
}
