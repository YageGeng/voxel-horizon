//! The sky's light on open ground by time of day, for light the voxel shaders compute outside
//! Bevy's PBR: daylight that reddens and fades as the sun sets, then the night's blue ambient,
//! like vanilla `visual/sky_light_factor` and `visual/sky_light_color`.

use bevy::asset::RenderAssetUsages;
use bevy::light::SunDisk;
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::storage::ShaderBuffer;
use voxel_state::DayTime;

use super::{CameraEnvironment, DayTimeVisuals, SkyFrame};
use crate::ShaderOptions;

/// Share of the midday sun's light that crosses the game's atmosphere, by solar elevation:
/// the ground row of Bevy's transmittance LUT divided by its overhead value, as
/// `voxel_sun.wesl` `daylight` sees it, baked on the CPU for light that has no LUT at hand.
#[derive(Clone, Debug)]
pub struct Daylight([Vec3; Daylight::STEPS as usize + 1]);

impl Default for Daylight {
    /// Bakes the shares with the extinction terms and midpoint ray sampling of Bevy's
    /// `transmittance_lut.wesl`.
    fn default() -> Self {
        let atmosphere = CameraEnvironment::atmosphere(Handle::default());
        let medium = CameraEnvironment::medium();
        let radius = atmosphere.inner_radius;
        let height = atmosphere.outer_radius - radius;
        let samples = AtmosphereSettings::default().transmittance_lut_samples;
        // Extinction along the ray from the ground to the top of the air, `mu` the sine of
        // its elevation.
        let optical_depth = |mu: f32| {
            let projected = radius * mu;
            let exit = (projected * projected
                + height * (height + 2. * radius))
                .sqrt()
                - projected;
            let step = exit / samples as f32;
            let mut depth = Vec3::ZERO;
            for sample in 0..samples {
                let t = step * (sample as f32 + 0.5);
                let r = (radius * radius + t * (t + 2. * projected)).sqrt();
                let p = (1. - (r - radius) / height).clamp(0., 1.);
                for term in &medium.terms {
                    let dt = if sample == 0 { step * 0.5 } else { step };
                    depth += (term.absorption + term.scattering)
                        * (term.falloff.sample(p) * dt);
                }
            }
            depth
        };
        let zenith = optical_depth(1.);
        Self(std::array::from_fn(|i| {
            (zenith - optical_depth(i as f32 / Self::STEPS as f32))
                .exp()
                .clamp(Vec3::ZERO, Vec3::ONE)
        }))
    }
}

impl Daylight {
    /// Elevation steps from the horizon to the zenith; there is one share more.
    pub const STEPS: u32 = 64;

    /// The shares from the horizon to the zenith, evenly spaced in the sine of the elevation.
    #[must_use]
    pub fn shares(&self) -> &[Vec3] {
        &self.0
    }

    /// Daylight with the sun at sine `elevation`: the air's share, faded with the part of the
    /// sun's disk above the horizon, as the particle shaders' `surface_skylight` reads it.
    #[must_use]
    pub fn share(&self, elevation: f32) -> Vec3 {
        let elevation = elevation.clamp(-1., 1.);
        let disk = (0.5 + elevation.asin() / SunDisk::EARTH.angular_size)
            .clamp(0., 1.);
        let index = elevation.max(0.) * Self::STEPS as f32;
        #[expect(
            clippy::cast_sign_loss,
            reason = "the index is clamped to 0..=STEPS above"
        )]
        let lower = index as usize;
        let at = |i: usize| self.0.get(i).copied().unwrap_or(Vec3::ONE);
        at(lower).lerp(at((lower + 1).min(Self::STEPS as usize)), index.fract())
            * disk
    }

    /// Light of the sky on open ground at `time`, relative to the midday sun: the daylight
    /// share, plus [`DayTime::NIGHT_SKY`] as night falls. About white at noon and a dark blue
    /// at midnight, as vanilla's lightmap dims open ground.
    #[must_use]
    pub fn sky_light(&self, time: impl DayTimeVisuals) -> Vec3 {
        let sun = time.sky_rotation() * Vec3::Y;
        self.share(sun.y) + DayTime::NIGHT_SKY * time.night()
    }
}

/// The light every voxel shader reads at binding 111, in two `vec4`s: the sky's light, as
/// [`Daylight::sky_light`] gives it, and the ambient share water faces take, as
/// [`DayTime::water_ambient`] gives it, so water scatters only the light the sky still gives;
/// then the cave brightness option, the share of the day's light that is up, which dims
/// block light under the open sky, and [`DayTime::sky_factor`] for classic rendering. Holds
/// midday and the default cave brightness until the world being played first writes it;
/// scenes that never enter a world stay lit as at noon.
#[derive(Clone, Debug, ExtractResource, Resource)]
#[extract_app(bevy::render::RenderApp)]
pub struct SkyLight(pub Handle<ShaderBuffer>);

impl SkyLight {
    /// A buffer holding midday at the default cave brightness: white light, the full ambient
    /// on water, cave brightness 1 and all of the day's light. It has the full size from the
    /// start, so later writes keep the bind groups holding it valid.
    #[must_use]
    pub fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        let mut buffer = ShaderBuffer::new(
            Self::contents(&Daylight::default(), None, 1.).to_vec(),
            RenderAssetUsages::all(),
        );
        buffer.label = "voxel sky light".into();
        Self(buffers.add(buffer))
    }

    /// The buffer's two `vec4`s at `time`, midday without one, and `cave_brightness`.
    fn contents(
        daylight: &Daylight,
        time: Option<SkyFrame>,
        cave_brightness: f32,
    ) -> [Vec4; 2] {
        let (light, day, sky_factor) =
            time.map_or((Vec4::ONE, 1., 1.), |time| {
                (
                    daylight.sky_light(time).extend(time.water_ambient()),
                    1. - time.night(),
                    time.sky_factor(),
                )
            });
        [light, Vec4::new(cave_brightness, day, sky_factor, 0.)]
    }

    /// Lights every voxel shader as the sky does at `time`, midday without one, with
    /// `cave_brightness`. Same-sized contents are written into the existing GPU buffer, so
    /// bind groups holding it stay valid.
    pub fn set(
        &self,
        buffers: &mut Assets<ShaderBuffer>,
        daylight: &Daylight,
        time: Option<DayTime>,
        cave_brightness: f32,
    ) {
        self.write(
            buffers,
            Self::contents(daylight, time.map(SkyFrame::from), cave_brightness),
            0.,
        );
    }

    /// Compare against the last upload so small changes accumulate without dirtying
    /// an otherwise constant buffer or changing its binding.
    fn write(
        &self,
        buffers: &mut Assets<ShaderBuffer>,
        parts: [Vec4; 2],
        tolerance: f32,
    ) {
        if buffers
            .get(&self.0)
            .and_then(ShaderBuffer::cast_slice::<Vec4>)
            .is_some_and(|old| {
                old.len() == parts.len()
                    && old
                        .iter()
                        .zip(parts)
                        .all(|(a, b)| a.abs_diff_eq(b, tolerance))
            })
        {
            return;
        }
        if let Some(mut buffer) = buffers.get_mut(&self.0) {
            buffer.clear();
            for part in parts {
                buffer.extend(part.to_array());
            }
        }
    }

    /// Follows the time of day and the cave brightness option; runs only when the clock or
    /// the options changed, or the buffer was created.
    pub(crate) fn follow(
        time: Res<'_, SkyFrame>,
        options: Option<Res<'_, ShaderOptions>>,
        sky: Res<'_, Self>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
        daylight: Local<'_, Daylight>,
    ) {
        let cave = options
            .as_ref()
            .map_or(1., |options| options.lighting.cave_brightness);
        // Preserve exact settings and new bindings. In motion, throttle only changes
        // smaller than one part in 4096, retaining full frame cadence at twilight.
        let tolerance =
            if sky.is_added() || options.is_some_and(|o| o.is_changed()) {
                0.
            } else {
                1. / 4096.
            };
        sky.write(
            &mut buffers,
            Self::contents(&daylight, Some(*time), cave),
            tolerance,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The time at `ticks`, with the clock running.
    fn at(ticks: u64) -> Vec3 {
        Daylight::default().sky_light(DayTime {
            ticks,
            advance: true,
        })
    }

    /// Sub-threshold changes accumulate against the uploaded light, not the previous frame.
    #[test]
    fn sky_uploads_retain_small_changes_until_visible() {
        let mut buffers = Assets::<ShaderBuffer>::default();
        let sky = SkyLight::new(&mut buffers);
        let tolerance = 1. / 4096.;
        let initial = SkyLight::contents(&Daylight::default(), None, 1.);
        let [light, settings] = initial;
        for (step, expected) in
            [(0.5, light), (2., light - Vec4::X * 2. * tolerance)]
        {
            sky.write(
                &mut buffers,
                [light - Vec4::X * step * tolerance, settings],
                tolerance,
            );
            assert_eq!(
                buffers.get(&sky.0).unwrap().cast_slice::<Vec4>().unwrap(),
                &[expected, settings]
            );
        }
    }

    /// Noon's sky light is the near-white daylight the scenery was tuned under.
    #[test]
    fn noon_is_nearly_white() {
        let noon = at(6000);
        assert!(
            noon.min_element() > 0.9 && noon.max_element() <= 1.,
            "{noon}"
        );
    }

    /// Midnight keeps only vanilla's night sky light: dark, and blue 2.6 times red.
    #[test]
    fn midnight_is_dark_blue() {
        let midnight = at(18_000);
        let expected = Vec3::new(0.0790, 0.0790, 0.2051);
        assert!(midnight.abs_diff_eq(expected, 1e-3), "{midnight}");
    }

    /// The shares run from the reddened horizon up to white overhead; a low sun's light
    /// reddens and dims, and a set sun gives none.
    #[test]
    fn shares_brighten_toward_the_zenith() {
        let daylight = Daylight::default();
        let shares = daylight.shares();
        assert_eq!(shares.len(), Daylight::STEPS as usize + 1);
        let (horizon, zenith) = (shares[0], shares[Daylight::STEPS as usize]);
        assert!(
            horizon.x > horizon.z && horizon.max_element() < 0.5,
            "{horizon}"
        );
        assert!(zenith.abs_diff_eq(Vec3::ONE, 1e-6), "{zenith}");
        let low = daylight.share(0.1);
        assert!(low.x > low.z && low.max_element() < 0.9, "{low}");
        assert_eq!(daylight.share(-0.5), Vec3::ZERO);
    }
}
