//! Apply the shared sky sample to Bevy's directional and ambient lights.
use super::{DayTimeVisuals, SkyFrame};
use crate::Daylight;
use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use std::f32::consts::FRAC_PI_2;
use voxel_state::DayTime;

impl Daylight {
    /// Turns the sun to the time of day, with shadows only while it is up and shaders are on,
    /// and raises the night's ambient light as the sky's light dims. Runs only when the clock
    /// moved, a sun was spawned or the options changed.
    pub(crate) fn light(
        sky: Res<'_, SkyFrame>,
        options: Option<Res<'_, crate::ShaderOptions>>,
        mut ambient: ResMut<'_, GlobalAmbientLight>,
        mut suns: Query<'_, '_, (&mut Transform, &mut DirectionalLight)>,
    ) {
        // Follow the render clock even on frames without a simulation tick.
        let rotation = sky.sky_rotation();
        let classic = options.is_some_and(|options| options.classic);
        let shadows = (rotation * Vec3::Y).y > 0. && !classic;
        for (mut transform, mut light) in &mut suns {
            // The light shines along its -Z, from the sun toward the ground.
            transform.rotation = rotation * Quat::from_rotation_x(-FRAC_PI_2);
            if light.shadow_maps_enabled != shadows {
                light.shadow_maps_enabled = shadows;
                tracing::debug!(
                    "sun shadows {} at tick {}",
                    if shadows { "on" } else { "off" },
                    sky.tick_of_day()
                );
            }
        }
        // Keep constant daytime and nighttime values out of Bevy change detection.
        let brightness = DayTime::NIGHT_AMBIENT.max_element() * sky.night();
        if ambient.brightness.to_bits() != brightness.to_bits() {
            ambient.brightness = brightness;
        }
        if brightness > 0. {
            let color =
                DayTime::NIGHT_AMBIENT / DayTime::NIGHT_AMBIENT.max_element();
            let color = Color::linear_rgb(color.x, color.y, color.z);
            if ambient.color != color {
                ambient.color = color;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The day turns the sun's shadows on at noon, except while shaders are off.
    #[test]
    fn daytime_keeps_classic_sun_unshadowed() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(SkyFrame::from(DayTime {
            ticks: 6000,
            advance: false,
        }));
        world.init_resource::<GlobalAmbientLight>();
        world.insert_resource(crate::ShaderOptions::classic());
        let sun = world
            .spawn((Transform::default(), DirectionalLight::default()))
            .id();
        let shadows = |world: &mut World| {
            world.run_system_once(Daylight::light).unwrap();
            world
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        };
        assert!(!shadows(&mut world));
        world.insert_resource(crate::ShaderProfile::Low.options());
        assert!(shadows(&mut world));
    }
}
