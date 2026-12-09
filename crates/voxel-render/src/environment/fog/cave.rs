//! How deep in an enclosed cave each world camera is, the signal cave fog follows, like the
//! smoothed eye brightness Iris gives shader packs.

use std::f32::consts::LN_2;

use bevy::prelude::*;

use super::FogSettings;
use crate::CameraEnvironment;

impl CameraEnvironment {
    /// Blocks below sea level over which the cave factor grows from 0 to 1.
    const CAVE_DEPTH: f32 = 32.;
    /// Seconds for the cave factor to cover half the way to its target.
    const CAVE_HALF_LIFE: f32 = 0.5;

    /// The cave factor an eye at height `eye_y` with sky light `eye_sky` (0 to 1) tends to:
    /// it grows with depth below the sea and is capped by the sky the eye still sees, so cave
    /// mouths and caves above the sea stay clear. Worlds without a sea have no caves to fog.
    #[must_use]
    pub fn cave_target(
        eye_y: f32,
        sea_level: Option<f32>,
        eye_sky: f32,
    ) -> f32 {
        sea_level.map_or(0., |sea| {
            ((sea - eye_y) / Self::CAVE_DEPTH)
                .clamp(0., 1.)
                .min(1. - eye_sky)
        })
    }

    /// Eases every active world camera's cave factor toward its target.
    pub(crate) fn follow_cave(
        time: Res<'_, Time>,
        settings: Res<'_, FogSettings>,
        mut cameras: Query<'_, '_, (&Camera, &GlobalTransform, &mut Self)>,
    ) {
        for (camera, transform, mut environment) in &mut cameras {
            if !camera.is_active {
                continue;
            }
            let target = Self::cave_target(
                transform.translation().y,
                settings.sea_level,
                environment.eye_light.x,
            );
            let mut cave = environment.cave;
            cave.smooth_nudge(
                &target,
                LN_2 / Self::CAVE_HALF_LIFE,
                time.delta_secs(),
            );
            // Compare first so a settled factor does not mark the environment changed.
            if (cave - environment.cave).abs() > f32::EPSILON {
                environment.cave = cave;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Open sky, caves above sea level and sealess worlds stay clear; enclosed depth fills in.
    #[test]
    fn cave_target_needs_depth_and_no_sky() {
        let sea = Some(48.0);
        assert_eq!(CameraEnvironment::cave_target(70.0, sea, 1.0), 0.0);
        assert_eq!(CameraEnvironment::cave_target(60.0, sea, 0.0), 0.0);
        assert_eq!(CameraEnvironment::cave_target(40.0, sea, 0.0), 0.25);
        assert_eq!(CameraEnvironment::cave_target(10.0, sea, 0.0), 1.0);
        assert_eq!(CameraEnvironment::cave_target(10.0, sea, 0.5), 0.5);
        assert_eq!(CameraEnvironment::cave_target(10.0, None, 0.0), 0.0);
    }

    /// The cave factor eases toward its target, halfway in half a second.
    #[test]
    fn cave_eases_with_half_life() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .insert_resource(FogSettings {
                sea_level: Some(48.0),
                ..default()
            })
            .add_systems(Update, CameraEnvironment::follow_cave);
        let camera = app
            .world_mut()
            .spawn((
                Camera::default(),
                GlobalTransform::from_translation(Vec3::ZERO),
                CameraEnvironment::builder().eye_light(Vec2::ZERO).build(),
            ))
            .id();
        for _ in 0..50 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_millis(10));
            app.update();
        }
        let cave = app.world().get::<CameraEnvironment>(camera).unwrap().cave;
        assert!((cave - 0.5).abs() < 0.02, "{cave}");
    }
}
