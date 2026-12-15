//! Apply the shared sky sample to Bevy's directional and ambient lights.
use super::{DayTimeVisuals, SkyFrame};
use crate::{Daylight, WeatherFrame};
use bevy::light::{GlobalAmbientLight, SunDisk};
use bevy::prelude::*;
use std::f32::consts::FRAC_PI_2;
use voxel_core::DayTime;

impl Daylight {
    /// Roll of the shadow map around the beam. Voxel edges are axis aligned, so an
    /// unrolled map lets a whole straight silhouette cross into the next texel column
    /// at once; a shallow roll staggers those crossings along the edge.
    const SHADOW_GRID_ROLL: f32 = 12_f32.to_radians();

    /// Rotate the main light and project shadows from the visible sun or moon.
    /// The physical sky lights terrain and water from that same direction.
    pub(crate) fn light(
        sky: Res<'_, SkyFrame>,
        weather: Option<Res<'_, WeatherFrame>>,
        options: Option<Res<'_, crate::ShaderOptions>>,
        mut ambient: ResMut<'_, GlobalAmbientLight>,
        mut suns: Query<
            '_,
            '_,
            (&mut Transform, &mut DirectionalLight, Option<&mut SunDisk>),
        >,
    ) {
        // Follow the render clock even on frames without a simulation tick.
        let weather = weather.as_deref().copied().unwrap_or_default();
        let source = sky.illuminant();
        let classic = options.is_some_and(|options| options.classic);
        let energy = source.energy * weather.transmission();
        let strength = energy.max_element();
        let shadows =
            (source.rotation * Vec3::Y).y > 0. && strength > 0.001 && !classic;
        let tint = energy / strength.max(0.00001);
        // Roll around local Z so the beam still points at the sun or moon.
        let rotation = source.rotation
            * Quat::from_rotation_x(-FRAC_PI_2)
            * Quat::from_rotation_z(Self::SHADOW_GRID_ROLL);
        for (mut transform, mut light, disk) in &mut suns {
            // A textured phase quad draws the moon. Retain a nonzero angular
            // diameter in the atmosphere's horizon integration even at night.
            let disk_gain = if source.lunar { 0.0_f32 } else { 1. };
            if let Some(mut disk) = disk
                && disk.intensity.to_bits() != disk_gain.to_bits()
            {
                disk.intensity = disk_gain;
            }
            let color = Color::linear_rgb(tint.x, tint.y, tint.z);
            if light.color != color {
                light.color = color;
            }
            if transform.rotation != rotation {
                transform.rotation = rotation;
            }
            let beam = bevy::light::light_consts::lux::RAW_SUNLIGHT * strength;
            if light.illuminance.to_bits() != beam.to_bits() {
                light.illuminance = beam;
            }
            if light.shadow_maps_enabled != shadows {
                light.shadow_maps_enabled = shadows;
                tracing::debug!(
                    "{} shadows {} at tick {}",
                    if source.lunar { "lunar" } else { "solar" },
                    if shadows { "on" } else { "off" },
                    sky.tick_of_day()
                );
            }
        }
        // Keep constant daytime and nighttime values out of Bevy change detection.
        // Cloud-scattered light is softer and cooler than the direct beam.
        // A lightning flash raises ambient light, leaving the shadow direction stable.
        let overcast = (1. - weather.transmission()) * (1. - sky.night());
        let fill = Vec3::new(0.65, 0.79, 1.)
            * (overcast * 10_800. + weather.flash * 81_000.);
        let total = DayTime::NIGHT_AMBIENT
            * sky.night()
            * (1. - 0.42 * weather.air.cloud)
            + fill;
        let brightness = total.max_element();
        if ambient.brightness.to_bits() != brightness.to_bits() {
            ambient.brightness = brightness;
        }
        if brightness > 0. {
            let color = total / brightness;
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

    /// The moon takes over the same cascade atlas after twilight. No disk
    /// remains inside its textured phase or under the horizon at new moon.
    #[test]
    fn lunar_beam_tracks_phase_altitude_and_clouds() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.init_resource::<GlobalAmbientLight>();
        let key = world.spawn(SunDisk::EARTH).id();
        for (tick, visible, lunar) in [
            (0, true, true),
            (20 * DayTime::DAY, false, true),
            (DayTime::DAY / 2, true, false),
        ] {
            let frame = SkyFrame::from(DayTime {
                ticks: tick,
                advance: false,
            });
            world.insert_resource(frame);
            world.run_system_once(Daylight::light).unwrap();
            let light = world.get::<DirectionalLight>(key).unwrap();
            let disk = world.get::<SunDisk>(key).unwrap();
            let direction = -(*world.get::<Transform>(key).unwrap().forward());
            assert_eq!(light.shadow_maps_enabled, visible);
            assert_eq!(light.illuminance > 1., visible);
            assert_eq!(disk.intensity < 0.1, lunar);
            let source = if lunar {
                frame.moon_rotation() * Vec3::NEG_Y
            } else {
                frame.sky_rotation() * Vec3::Y
            };
            assert!(direction.abs_diff_eq(source, 1e-5));
        }
        let clear = world.get::<DirectionalLight>(key).unwrap().illuminance;
        world.insert_resource(
            WeatherFrame::builder()
                .air(voxel_core::WeatherKind::Storm.into())
                .drift(Vec2::ZERO)
                .snowy(false)
                .exposed(true)
                .flash(0.)
                .build(),
        );
        world.run_system_once(Daylight::light).unwrap();
        assert!(
            world.get::<DirectionalLight>(key).unwrap().illuminance
                < clear * 0.2
        );
    }

    /// The day turns the sun's shadows on at noon, except while shaders are off.
    #[test]
    fn daytime_keeps_classic_sun_unshadowed() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(SkyFrame::from(DayTime {
            ticks: 12 * DayTime::HOUR,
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
