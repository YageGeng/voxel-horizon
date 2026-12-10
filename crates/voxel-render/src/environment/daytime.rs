//! The time of day and what the vanilla day timeline (`timeline/day.json`, `moon.json`) derives
//! from it: where the sun, moon and stars stand, how bright the stars shine and how dark
//! the night is.

use std::f32::consts::FRAC_PI_2;

use bevy::light::{GlobalAmbientLight, SunDisk};
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;

/// The time of day in game ticks, like vanilla `DayTime`: 24000 a day, counted from the
/// world's first sunrise.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
pub struct DayTime {
    /// Game ticks since the world's first sunrise.
    pub ticks: u64,
    /// Whether game ticks advance the clock, like vanilla `advance_time` game rule.
    pub advance: bool,
}

impl Default for DayTime {
    /// A new world's first sunrise, with the clock running.
    fn default() -> Self {
        Self {
            ticks: 0,
            advance: true,
        }
    }
}

/// Keyframes of one of the vanilla day timeline tracks, `(tick of the day, value)` in tick order,
/// linear in between and wrapping around the day.
struct Track(&'static [(u16, f32)]);

impl Track {
    /// The value at `tick` of the day.
    fn sample(&self, tick: u64) -> f32 {
        let Some(&(first, first_value)) = self.0.first() else {
            return 0.;
        };
        let day = DayTime::DAY as f32;
        // Ticks before the first keyframe run on from the previous day's last one.
        let mut tick = (tick % DayTime::DAY) as f32;
        if tick < f32::from(first) {
            tick += day;
        }
        let keys = self
            .0
            .iter()
            .map(|&(at, value)| (f32::from(at), value))
            .chain(std::iter::once((f32::from(first) + day, first_value)));
        keys.clone()
            .zip(keys.skip(1))
            .find(|&(_, (to, _))| tick < to)
            .map_or(first_value, |((from, start), (to, end))| {
                start + (end - start) * (tick - from) / (to - from)
            })
    }
}

impl DayTime {
    /// Game ticks in a day.
    pub const DAY: u64 = 24_000;
    /// The tick whose sun the scenery was tuned under; examples stop the clock here so
    /// their shots stay comparable.
    pub const TUNED: u64 = 4091;
    /// How far the sun's path leans south (+Z) from the zenith. Vanilla sun crosses the
    /// zenith; the lean keeps noon shadows off the vertical and puts the sun the scenery
    /// was tuned under on the path, at [`Self::TUNED`].
    const TILT: f32 = 17_f32.to_radians();
    /// Vanilla `visual/star_brightness`, the brightness of the stars at night.
    const STARS: Track = Track(&[
        (92, 0.037),
        (627, 0.),
        (11_373, 0.),
        (11_732, 0.016),
        (11_959, 0.044),
        (12_399, 0.143),
        (12_729, 0.258),
        (13_228, 0.5),
        (22_772, 0.5),
        (23_032, 0.364),
        (23_356, 0.225),
        (23_758, 0.101),
    ]);
    /// Vanilla `visual/sky_light_factor`, which dims the sky's light at night; its
    /// `visual/sky_light_color` turns blue on the same keyframes.
    const SKY_LIGHT: Track =
        Track(&[(730, 1.), (11_270, 1.), (13_140, 0.24), (22_860, 0.24)]);
    /// Mist over valleys and water: full at sunrise, gone two game hours later, light from
    /// dusk through the night and rising again before dawn. Not a vanilla track.
    const MIST: Track = Track(&[
        (500, 1.),
        (2000, 0.),
        (11_500, 0.),
        (13_500, 0.3),
        (22_000, 0.3),
        (23_500, 1.),
    ]);
    /// Ambient light, in cd/m², that lights open ground on a full night in place of vanilla
    /// night lightmap, which at the default brightness leaves a texture about 0.32 of its
    /// sRGB color and 0.49 in blue. Blue is 2.6 times red, that ratio in linear light;
    /// the level puts mid-toned ground near the vanilla game's after ACES tone mapping, whose toe
    /// darkens dark ground more and leaves light ground brighter.
    pub const NIGHT_AMBIENT: Vec3 = Vec3::new(10_000., 10_000., 26_000.);
    /// Vanilla night lightmap under open sky, in linear light relative to the day's: the
    /// 0.49 of sRGB blue it leaves a texture (0.2051 linear), at the [`Self::NIGHT_AMBIENT`]
    /// hue. Light computed outside Bevy's PBR, such as water's scattering, dims by it, as it
    /// has no ambient term or tone mapping to tune against.
    pub const NIGHT_SKY: Vec3 = Vec3::new(
        Self::NIGHT_AMBIENT.x * Self::NIGHT_SKY_SCALE,
        Self::NIGHT_AMBIENT.y * Self::NIGHT_SKY_SCALE,
        0.2051,
    );
    /// [`Self::NIGHT_SKY`] per cd/m² of [`Self::NIGHT_AMBIENT`].
    const NIGHT_SKY_SCALE: f32 = 0.2051 / Self::NIGHT_AMBIENT.z;
    /// Share of Bevy's ambient light that water faces take at full night. Water has no
    /// diffuse color of its own; its texture stands in for the light it scatters, which dims
    /// to [`Self::NIGHT_SKY`], where rough faces keep 0.45 of [`Self::NIGHT_AMBIENT`] at
    /// Bevy's EV 13 exposure, 1 / (1.2 × 2¹³). Both share one hue, so one ratio, about 0.17,
    /// dims the texture with the scattering.
    const NIGHT_WATER_AMBIENT: f32 =
        Self::NIGHT_SKY_SCALE * (1.2 * 8192.) / 0.45;

    /// Advances one game tick, unless the clock is stopped.
    pub fn tick(&mut self) {
        if self.advance {
            self.ticks += 1;
        }
    }

    /// Vanilla `visual/sun_angle` in radians: 0 at noon with the sun overhead, a full turn a
    /// day, eased by `cubic_bezier(0.362, 0.241, 0.638, 0.759)` so the sun crosses the
    /// horizon faster than the zenith.
    #[must_use]
    pub fn sun_angle(self) -> f32 {
        let bezier = |s: f32, (a, b): (f32, f32)| {
            3. * (1. - s) * (1. - s) * s * a
                + 3. * (1. - s) * s * s * b
                + s * s * s
        };
        let progress = ((self.ticks + Self::DAY - 6000) % Self::DAY) as f32
            / Self::DAY as f32;
        // The curve's x is monotonic, so bisection finds its parameter.
        let (mut low, mut high) = (0_f32, 1_f32);
        for _ in 0..24 {
            let mid = (low + high) / 2.;
            if bezier(mid, (0.362, 0.638)) < progress {
                low = mid;
            } else {
                high = mid;
            }
        }
        bezier((low + high) / 2., (0.241, 0.759)) * std::f32::consts::TAU
    }

    /// The sky's rotation: vanilla celestial frame, whose +Y points at the sun, turned by
    /// [`Self::sun_angle`] from east (+X) over to west and leaned by [`Self::TILT`]. The
    /// moon sits at its -Y and the stars turn with it, as vanilla `moon_angle` and
    /// `star_angle` follow the sun's.
    #[must_use]
    pub fn sky_rotation(self) -> Quat {
        Quat::from_rotation_x(Self::TILT)
            * Quat::from_rotation_z(self.sun_angle())
    }

    /// The moon's phase, 0 (full) to 7, a new one each day, like vanilla `moon.json`.
    #[must_use]
    pub fn moon_phase(self) -> u64 {
        self.ticks / Self::DAY % 8
    }

    /// Vanilla `visual/star_brightness`: 0 by day up to 0.5 at night.
    #[must_use]
    pub fn star_brightness(self) -> f32 {
        Self::STARS.sample(self.ticks)
    }

    /// The mist's share of its full density at this time of day.
    #[must_use]
    pub fn mist(self) -> f32 {
        Self::MIST.sample(self.ticks)
    }

    /// Light shaft strength for the sun's height, as Complementary weakens shafts toward
    /// noon: an eighth with the sun overhead, all of it on the horizon, and none once the
    /// sun has set, when the shaft passes are skipped.
    #[must_use]
    pub fn shaft_strength(self) -> f32 {
        let height = (self.sky_rotation() * Vec3::Y).y;
        if height < -SunDisk::EARTH.angular_size {
            return 0.;
        }
        (1. - height.clamp(0., 1.)).powi(2) * 0.875 + 0.125
    }

    /// Vanilla `visual/sky_light_factor`: 1 by day down to 0.24 at night, which scales the
    /// sky's light in classic rendering.
    #[must_use]
    pub fn sky_factor(self) -> f32 {
        Self::SKY_LIGHT.sample(self.ticks)
    }

    /// How far into night the sky's light has dimmed, 0 by day to 1 at night, following
    /// Vanilla `visual/sky_light_factor`.
    #[must_use]
    pub fn night(self) -> f32 {
        (1. - Self::SKY_LIGHT.sample(self.ticks)) / (1. - 0.24)
    }

    /// Share of Bevy's ambient light water faces take: all of the daytime sky's, easing to
    /// [`Self::NIGHT_WATER_AMBIENT`] of the night's ambient as night falls.
    #[must_use]
    pub fn water_ambient(self) -> f32 {
        1.0.lerp(Self::NIGHT_WATER_AMBIENT, self.night())
    }

    /// Turns the sun to the time of day, with shadows only while it is up and shaders are on,
    /// and raises the night's ambient light as the sky's light dims. Runs only when the clock
    /// moved, a sun was spawned or the options changed.
    pub(crate) fn light(
        time: Res<'_, Self>,
        options: Option<Res<'_, crate::ShaderOptions>>,
        mut ambient: ResMut<'_, GlobalAmbientLight>,
        mut suns: Query<'_, '_, (&mut Transform, &mut DirectionalLight)>,
    ) {
        let rotation = time.sky_rotation();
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
                    time.ticks
                );
            }
        }
        let night = Self::NIGHT_AMBIENT * time.night();
        let brightness = night.max_element();
        ambient.brightness = brightness;
        if brightness > 0. {
            ambient.color = Color::linear_rgb(
                night.x / brightness,
                night.y / brightness,
                night.z / brightness,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The time at `ticks`, with the clock running.
    fn at(ticks: u64) -> DayTime {
        DayTime {
            ticks,
            advance: true,
        }
    }

    /// The day turns the sun's shadows on at noon, except while shaders are off.
    #[test]
    fn daytime_keeps_classic_sun_unshadowed() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(at(6000));
        world.init_resource::<GlobalAmbientLight>();
        world.insert_resource(crate::ShaderOptions::classic());
        let sun = world
            .spawn((Transform::default(), DirectionalLight::default()))
            .id();
        let shadows = |world: &mut World| {
            world.run_system_once(DayTime::light).unwrap();
            world
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        };
        assert!(!shadows(&mut world));
        world.insert_resource(crate::ShaderProfile::Low.options());
        assert!(shadows(&mut world));
    }

    /// The sun follows the vanilla eased angle: low in the east at sunrise, overhead at noon,
    /// low in the west at sunset and underfoot at midnight, the same every day.
    #[test]
    fn the_sun_follows_vanilla_angle() {
        for (ticks, degrees) in [
            (0, 282.37),
            (6000, 0.),
            (12_000, 77.63),
            (18_000, 180.),
            (24_000 * 3 + 12_000, 77.63),
        ] {
            let angle = at(ticks).sun_angle().to_degrees() % 360.;
            assert!((angle - degrees).abs() < 0.01, "{ticks}: {angle}");
        }
        let sunrise = at(0).sky_rotation() * Vec3::Y;
        assert!(sunrise.x > 0.9 && sunrise.y > 0.2, "{sunrise}");
        let sunset = at(12_000).sky_rotation() * Vec3::Y;
        assert!(sunset.x < -0.9 && sunset.y > 0.2, "{sunset}");
        // The tuned scenery's sun, (0.4, 1, 0.3) normalized.
        let tuned = at(DayTime::TUNED).sky_rotation() * Vec3::Y;
        assert!(
            tuned.angle_between(Vec3::new(0.4, 1., 0.3)) < 0.01,
            "{tuned}"
        );
    }

    /// Stars and night darkness follow the vanilla keyframes and ease linearly between them,
    /// across midnight's wrap too.
    #[test]
    fn stars_and_night_follow_vanilla_keyframes() {
        for (ticks, stars, night) in [
            (6000, 0., 0.),
            (13_228, 0.5, 1.),
            (18_000, 0.5, 1.),
            (12_205, 0.0994, 0.5),
            // Halfway from the last keyframe at 23758 to the first, 92, of the next day.
            (24_000 * 2 + 23_925, 0.069, 0.4305),
        ] {
            let time = at(ticks);
            assert!(
                (time.star_brightness() - stars).abs() < 1e-3,
                "{ticks}: {}",
                time.star_brightness()
            );
            assert!(
                (time.night() - night).abs() < 1e-3,
                "{ticks}: {}",
                time.night()
            );
        }
    }

    /// Water faces keep the day's ambient and take about a sixth of the night's, the share
    /// that dims them with the light water scatters.
    #[test]
    fn water_takes_a_sixth_of_the_night_ambient() {
        assert_eq!(at(6000).water_ambient(), 1.);
        let midnight = at(18_000).water_ambient();
        assert!((midnight - 0.2051 / 1.1902).abs() < 1e-3, "{midnight}");
        assert!(
            DayTime::NIGHT_SKY
                .abs_diff_eq(Vec3::new(0.0789, 0.0789, 0.2051), 1e-4),
            "{}",
            DayTime::NIGHT_SKY
        );
    }

    /// Mist is full at sunrise, gone by mid-morning, light all night, and rises before dawn.
    #[test]
    fn mist_follows_its_keyframes() {
        for (ticks, mist) in [
            (0, 1.0),
            (1250, 0.5),
            (6000, 0.0),
            (18_000, 0.3),
            (22_750, 0.65),
            (23_999, 1.0),
            (24_000 + 250, 1.0),
        ] {
            let sampled = at(ticks).mist();
            assert!((sampled - mist).abs() < 1e-3, "{ticks}: {sampled}");
        }
    }

    /// Shafts are weakest with the sun high and strongest low in the sky.
    #[test]
    fn shafts_weaken_toward_noon() {
        let noon = at(6000).shaft_strength();
        let low = at(12_000).shaft_strength();
        assert!((0.125..0.13).contains(&noon), "{noon}");
        assert!(low > 0.6, "{low}");
        assert_eq!(at(18_000).shaft_strength(), 0., "midnight");
    }

    /// The moon starts full and wanes, one phase a day over eight days.
    #[test]
    fn the_moon_changes_phase_each_day() {
        assert_eq!(
            [0, 23_999, 24_000, 7 * 24_000, 8 * 24_000 + 5]
                .map(|ticks| at(ticks).moon_phase()),
            [0, 0, 1, 7, 0]
        );
    }

    /// A stopped clock stays put.
    #[test]
    fn a_stopped_clock_does_not_tick() {
        let mut time = at(10);
        time.tick();
        assert_eq!(time.ticks, 11);
        time.advance = false;
        time.tick();
        assert_eq!(time.ticks, 11);
    }
}
