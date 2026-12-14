//! Continuous celestial motion shared by terrain, water, the sky and shadows.
mod clock;
mod light;

use bevy::light::SunDisk;
use bevy::prelude::*;
use voxel_core::DayTime;

pub use clock::SkyFrame;

/// The lowest open-sky light fraction used by the inexpensive lighting path.
const STARLIGHT: f32 = 0.24;
/// Match water scattering to the illumination of a matte surface under the same exposure.
const NIGHT_WATER_AMBIENT: f32 =
    0.2051 / DayTime::NIGHT_AMBIENT.z * (1.2 * 8192.) / 0.45;

/// Convert a fractional civil tick into the orbit shared by snapshots and interpolated frames.
fn orbit(tick: f64) -> f32 {
    ((tick / DayTime::DAY as f64 - 0.5) * std::f64::consts::TAU) as f32
}

/// A solar day starts at midnight. In this Y-up coordinate system sunrise is
/// due east (+X) and noon points straight up. All passes use this same orbit.
pub trait DayTimeVisuals: Copy {
    /// Fractional simulation ticks since the start of the current solar day.
    #[must_use]
    fn tick_of_day(self) -> f64;

    /// Complete days elapsed, retained separately for precision in old worlds.
    #[must_use]
    fn day_index(self) -> u64;

    /// Diffuse night illuminance in the three linear color channels.
    const NIGHT_AMBIENT: Vec3 = Vec3::new(10_000., 10_000., 26_000.);
    /// Relative skylight for effects that do not use the scene's ambient light.
    const NIGHT_SKY: Vec3 = Vec3::new(0.0789, 0.0789, 0.2051);

    /// Angle about the horizon's north axis, measured from noon.
    #[must_use]
    fn sun_angle(self) -> f32 {
        orbit(self.tick_of_day())
    }

    /// Rotate the sky frame's positive Y axis into the apparent sun direction.
    #[must_use]
    fn sky_rotation(self) -> Quat {
        Quat::from_rotation_z(self.sun_angle())
    }

    /// Fraction of the 40-day lunar orbit. Quantization only happens when choosing
    /// a phase sprite, so the moon moves continuously through the star field.
    #[must_use]
    fn lunar_orbit(self) -> f32 {
        ((self.day_index() % 40) as f64 / 40.
            + self.tick_of_day() / (40 * DayTime::DAY) as f64) as f32
    }

    /// Rotate the anti-solar point around the slightly inclined lunar axis.
    #[must_use]
    fn moon_rotation(self) -> Quat {
        let axis = Vec3::new(0.1, 0.1, -1.).normalize();
        Quat::from_axis_angle(axis, self.lunar_orbit() * std::f32::consts::TAU)
            * self.sky_rotation()
    }

    /// Closest of the eight atlas phases, starting with the full moon.
    #[must_use]
    #[expect(
        clippy::cast_sign_loss,
        reason = "The lunar orbit is a fraction of a positive period."
    )]
    fn moon_phase(self) -> u64 {
        (self.lunar_orbit() * 8.).round() as u64 % 8
    }

    /// Stars appear as the sun moves below the horizon and twilight fades.
    #[must_use]
    fn star_brightness(self) -> f32 {
        let elevation = (self.sky_rotation() * Vec3::Y).y;
        0.5 * (1. - twilight(-0.22, 0.015, elevation))
    }

    /// Radiative cooling gathers fog in the valleys before dawn. It disperses
    /// through the morning and stays light during the evening.
    #[must_use]
    fn mist(self) -> f32 {
        let sun = self.sky_rotation() * Vec3::Y;
        let morning = twilight(-0.1, 0.75, sun.x);
        (0.23 + 0.77 * morning) * (1. - twilight(0.0, 0.55, sun.y))
    }

    /// Longer paths through air make shafts stronger toward the horizon.
    #[must_use]
    fn shaft_strength(self) -> f32 {
        let height = (self.sky_rotation() * Vec3::Y).y;
        if height < -SunDisk::EARTH.angular_size {
            return 0.;
        }
        (1. - height.clamp(0., 1.)).powi(2) * 0.875 + 0.125
    }

    /// Relative sky contribution in the low-cost renderer.
    #[must_use]
    fn sky_factor(self) -> f32 {
        sky_factor((self.sky_rotation() * Vec3::Y).y)
    }

    /// Night fraction, including civil twilight on either side of the horizon.
    #[must_use]
    fn night(self) -> f32 {
        ((1. - self.sky_factor()) / (1. - STARLIGHT)).clamp(0., 1.)
    }

    /// Share of ambient light scattered by the water surface.
    #[must_use]
    fn water_ambient(self) -> f32 {
        1.0.lerp(NIGHT_WATER_AMBIENT, self.night())
    }
}

/// Day and night share one directional shadow atlas. Its source can change
/// only below the twilight horizon, where the direct solar beam is already gone.
pub(super) struct Illuminant {
    pub(super) rotation: Quat,
    pub(super) energy: Vec3,
    pub(super) lunar: bool,
}

impl SkyFrame {
    /// Express sunlight and moonlight in noon irradiance units. The two paths
    /// both fade to zero at handover, so the atlas never jumps under a lit scene.
    pub(super) fn illuminant(self) -> Illuminant {
        let altitude = (self.sky_rotation() * Vec3::Y).y;
        if altitude >= -0.15 {
            return Illuminant {
                rotation: self.sky_rotation(),
                energy: Vec3::splat(twilight(-0.15, -0.09, altitude)),
                lunar: false,
            };
        }
        let rotation =
            self.moon_rotation() * Quat::from_rotation_z(std::f32::consts::PI);
        let elevation = (rotation * Vec3::Y).y;
        let phase =
            0.5 + 0.5 * (self.lunar_orbit() * std::f32::consts::TAU).cos();
        let intensity = phase
            * phase
            * twilight(0., 0.22, elevation)
            * twilight(0.15, 0.26, -altitude);
        Illuminant {
            rotation,
            energy: Vec3::new(0.028, 0.048, 0.077) * intensity,
            lunar: true,
        }
    }
}

/// Use a continuous first derivative at both ends of an elevation interval.
fn twilight(low: f32, high: f32, height: f32) -> f32 {
    let t = ((height - low) / (high - low)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// The lower atmosphere scatters light before the disk appears and after it sets.
fn sky_factor(elevation: f32) -> f32 {
    STARLIGHT.lerp(1., twilight(-0.18, 0.16, elevation))
}

impl DayTimeVisuals for DayTime {
    /// Reduce the integer counter before conversion to retain subsecond precision.
    fn tick_of_day(self) -> f64 {
        (self.ticks % Self::DAY) as f64
    }

    /// Resolve the exact day for fixed-time scenes and offline queries.
    fn day_index(self) -> u64 {
        self.ticks / Self::DAY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sample civil time by integral hour, including hours beyond the first day.
    fn at(hour: u64) -> DayTime {
        DayTime {
            ticks: hour * DayTime::HOUR,
            advance: false,
        }
    }

    /// Shadow casting, shafts and star visibility agree about each horizon crossing.
    #[test]
    fn orbit_and_twilight_follow_solar_elevation() {
        for (hour, axis) in [
            (0, Vec3::NEG_Y),
            (6, Vec3::X),
            (12, Vec3::Y),
            (18, Vec3::NEG_X),
            (24, Vec3::NEG_Y),
        ] {
            assert!(
                (at(hour).sky_rotation() * Vec3::Y).abs_diff_eq(axis, 1e-5)
            );
        }
        assert_eq!(at(0).star_brightness(), 0.5);
        assert_eq!(at(0).shaft_strength(), 0.);
        assert_eq!(at(12).star_brightness(), 0.);
        assert_eq!(at(12).mist(), 0.);
        assert!(at(6).mist() > at(18).mist());
        assert!(at(18).shaft_strength() > at(12).shaft_strength());
        assert!((0.45..0.55).contains(&at(6).night()));
        assert!((0.16..0.18).contains(&at(0).water_ambient()));
        assert_eq!(at(12).water_ambient(), 1.);
    }

    /// The moon returns to the same part of the sky after all eight phases.
    #[test]
    fn inclined_moon_completes_its_orbit_in_forty_days() {
        for phase in 0..=8 {
            assert_eq!(at(phase * 5 * 24).moon_phase(), phase % 8);
        }
        let moon = |hour| at(hour).moon_rotation() * Vec3::NEG_Y;
        assert!(moon(0).abs_diff_eq(moon(40 * 24), 1e-5));
        assert!(moon(0).y > 0.99 && moon(20 * 24).y < -0.9);
        assert!(moon(30 * 24).z.abs() > 0.18);
    }
}
