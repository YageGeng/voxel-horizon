//! The value catalog: one entry per shader option, with its domain and the code that reads and
//! writes it on [`ShaderOptions`]. The settings screen, change marks, reset and repair all go
//! through it, so adding an option needs only its presentation entries on the settings
//! screen, not new widgets.

use std::ops::RangeInclusive;

use super::{
    AntiAliasing, AtmosphereOptions, CloudQuality, ColoredLight,
    HorizonDistance, LightingOptions, Occlusion, PostOptions, ShaderOptions,
    ShadowCascades, ShadowMapSize, ShaftQuality, SoftShadows, ToneMapper,
    WaterReflections,
};

/// One option's value, as the settings screen passes it around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OptionValue {
    /// Position in a list of choices.
    Index(usize),
    /// A slider value.
    Number(f32),
    /// A switch.
    Flag(bool),
}

/// The values an option can take.
#[derive(Clone, Debug, PartialEq)]
pub enum OptionDomain {
    /// One of this many choices.
    Choices(usize),
    /// A number inside `range`, on multiples of `step`.
    Range {
        /// Smallest and largest value.
        range: RangeInclusive<f32>,
        /// Distance between neighboring values.
        step: f32,
    },
    /// On or off.
    Flag,
}

/// Every option the shader settings screen offers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ShaderOption {
    /// [`ShadowOptions::map_size`](super::ShadowOptions::map_size).
    ShadowMapSize,
    /// [`ShadowOptions::cascades`](super::ShadowOptions::cascades).
    ShadowCascades,
    /// [`ShadowOptions::soft_shadows`](super::ShadowOptions::soft_shadows).
    SoftShadows,
    /// [`LightingOptions::emission`].
    TextureEmission,
    /// [`LightingOptions::terrain`].
    TerrainLighting,
    /// [`LightingOptions::ambient`].
    AmbientModel,
    /// [`LightingOptions::occlusion`].
    Occlusion,
    /// [`LightingOptions::colored_light`].
    ColoredLight,
    /// [`LightingOptions::held_light`].
    HeldLight,
    /// [`LightingOptions::local_shadows`].
    LocalShadows,
    /// [`LightingOptions::cave_brightness`].
    CaveBrightness,
    /// [`AtmosphereOptions::cave_fog`].
    CaveFog,
    /// [`AtmosphereOptions::morning_mist`].
    MorningMist,
    /// [`AtmosphereOptions::sun_glow`].
    SunGlow,
    /// [`AtmosphereOptions::clouds`].
    Clouds,
    /// [`AtmosphereOptions::horizon`].
    Horizon,
    /// [`AtmosphereOptions::light_shafts`].
    LightShafts,
    /// [`AtmosphereOptions::fog_density`].
    FogDensity,
    /// [`PostOptions::anti_aliasing`].
    AntiAliasing,
    /// [`PostOptions::sharpening`].
    Sharpening,
    /// [`PostOptions::bloom`].
    Bloom,
    /// [`PostOptions::eye_adaptation`].
    EyeAdaptation,
    /// [`PostOptions::exposure_compensation`].
    ExposureCompensation,
    /// [`PostOptions::tone_mapper`].
    ToneMapper,
    /// [`PostOptions::saturation`].
    Saturation,
    /// [`PostOptions::render_scale`].
    RenderScale,
    /// [`WaterOptions::detail`](super::WaterOptions::detail).
    WaterDetail,
    /// [`WaterOptions::caustics`](super::WaterOptions::caustics).
    WaterCaustics,
    /// [`WaterOptions::reflections`](super::WaterOptions::reflections).
    WaterReflections,
}

/// An option whose value is one of a fixed list of variants.
pub trait Choices: Copy + Default + PartialEq + 'static {
    /// The variants in menu order.
    const ALL: &'static [Self];

    /// This variant's position in [`Self::ALL`].
    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&c| c == self)
            .unwrap_or_default()
    }

    /// The next variant, or the previous one when not `forward`, wrapping around the list.
    #[must_use]
    fn step(self, forward: bool) -> Self {
        let back = Self::ALL.len().saturating_sub(1);
        Self::at(self.index() + if forward { 1 } else { back })
    }

    /// The variant at `index`, wrapping past either end of the list.
    fn at(index: usize) -> Self {
        Self::ALL
            .get(index % Self::ALL.len().max(1))
            .copied()
            .unwrap_or_default()
    }
}

impl ShaderOption {
    /// All options in menu order.
    pub const ALL: [Self; 29] = [
        Self::ShadowMapSize,
        Self::ShadowCascades,
        Self::SoftShadows,
        Self::TextureEmission,
        Self::TerrainLighting,
        Self::AmbientModel,
        Self::Occlusion,
        Self::ColoredLight,
        Self::HeldLight,
        Self::LocalShadows,
        Self::CaveBrightness,
        Self::CaveFog,
        Self::MorningMist,
        Self::SunGlow,
        Self::Clouds,
        Self::Horizon,
        Self::LightShafts,
        Self::FogDensity,
        Self::WaterDetail,
        Self::WaterCaustics,
        Self::WaterReflections,
        Self::AntiAliasing,
        Self::Sharpening,
        Self::Bloom,
        Self::EyeAdaptation,
        Self::ExposureCompensation,
        Self::ToneMapper,
        Self::Saturation,
        Self::RenderScale,
    ];

    /// The values this option can take.
    #[must_use]
    pub fn domain(self) -> OptionDomain {
        let percent = |range| OptionDomain::Range { range, step: 0.05 };
        match self {
            Self::ShadowMapSize => {
                OptionDomain::Choices(ShadowMapSize::ALL.len())
            },
            Self::ShadowCascades => {
                OptionDomain::Choices(ShadowCascades::ALL.len())
            },
            Self::AntiAliasing => {
                OptionDomain::Choices(AntiAliasing::ALL.len())
            },
            Self::ToneMapper => OptionDomain::Choices(ToneMapper::ALL.len()),
            Self::SoftShadows => OptionDomain::Choices(SoftShadows::ALL.len()),
            Self::TerrainLighting => {
                OptionDomain::Choices(super::TerrainLighting::ALL.len())
            },
            Self::Occlusion => OptionDomain::Choices(Occlusion::ALL.len()),
            Self::ColoredLight => {
                OptionDomain::Choices(ColoredLight::ALL.len())
            },
            Self::CaveBrightness => percent(LightingOptions::CAVE_BRIGHTNESS),
            Self::Horizon => OptionDomain::Choices(HorizonDistance::ALL.len()),
            Self::Clouds => OptionDomain::Choices(CloudQuality::ALL.len()),
            Self::LightShafts => OptionDomain::Choices(ShaftQuality::ALL.len()),
            Self::WaterReflections => {
                OptionDomain::Choices(WaterReflections::ALL.len())
            },
            Self::FogDensity => percent(AtmosphereOptions::FOG_DENSITY),
            Self::RenderScale => percent(PostOptions::RENDER_SCALE),
            Self::Sharpening => percent(PostOptions::SHARPENING),
            Self::Bloom => percent(PostOptions::BLOOM),
            Self::Saturation => percent(PostOptions::SATURATION),
            Self::ExposureCompensation => OptionDomain::Range {
                range: PostOptions::EXPOSURE_COMPENSATION,
                step: 0.25,
            },
            Self::EyeAdaptation
            | Self::TextureEmission
            | Self::HeldLight
            | Self::LocalShadows
            | Self::AmbientModel
            | Self::CaveFog
            | Self::MorningMist
            | Self::SunGlow
            | Self::WaterDetail
            | Self::WaterCaustics => OptionDomain::Flag,
        }
    }

    /// This option's current value in `options`.
    #[must_use]
    pub fn get(self, options: &ShaderOptions) -> OptionValue {
        let post = &options.post;
        let atmosphere = &options.atmosphere;
        match self {
            Self::ShadowMapSize => {
                OptionValue::Index(options.shadows.map_size.index())
            },
            Self::ShadowCascades => {
                OptionValue::Index(options.shadows.cascades.index())
            },
            Self::AntiAliasing => {
                OptionValue::Index(post.anti_aliasing.index())
            },
            Self::ToneMapper => OptionValue::Index(post.tone_mapper.index()),
            Self::Sharpening => OptionValue::Number(post.sharpening),
            Self::Bloom => OptionValue::Number(post.bloom),
            Self::Saturation => OptionValue::Number(post.saturation),
            Self::ExposureCompensation => {
                OptionValue::Number(post.exposure_compensation)
            },
            Self::EyeAdaptation => OptionValue::Flag(post.eye_adaptation),
            Self::TextureEmission => {
                OptionValue::Flag(options.lighting.emission)
            },
            Self::SoftShadows => {
                OptionValue::Index(options.shadows.soft_shadows.index())
            },
            Self::Occlusion => {
                OptionValue::Index(options.lighting.occlusion.index())
            },
            Self::ColoredLight => {
                OptionValue::Index(options.lighting.colored_light.index())
            },
            Self::HeldLight => OptionValue::Flag(options.lighting.held_light),
            Self::LocalShadows => {
                OptionValue::Flag(options.lighting.local_shadows)
            },
            Self::TerrainLighting => {
                OptionValue::Index(options.lighting.terrain.index())
            },
            Self::AmbientModel => OptionValue::Flag(options.lighting.ambient),
            Self::CaveBrightness => {
                OptionValue::Number(options.lighting.cave_brightness)
            },
            Self::CaveFog => OptionValue::Flag(atmosphere.cave_fog),
            Self::MorningMist => OptionValue::Flag(atmosphere.morning_mist),
            Self::SunGlow => OptionValue::Flag(atmosphere.sun_glow),
            Self::Horizon => OptionValue::Index(atmosphere.horizon.index()),
            Self::Clouds => OptionValue::Index(atmosphere.clouds.index()),
            Self::LightShafts => {
                OptionValue::Index(atmosphere.light_shafts.index())
            },
            Self::FogDensity => OptionValue::Number(atmosphere.fog_density),
            Self::RenderScale => OptionValue::Number(post.render_scale),
            Self::WaterDetail => OptionValue::Flag(options.water.detail),
            Self::WaterCaustics => OptionValue::Flag(options.water.caustics),
            Self::WaterReflections => {
                OptionValue::Index(options.water.reflections.index())
            },
        }
    }

    /// Writes `value` into `options`: numbers are clamped into the range and snapped to the
    /// step, choice indices wrap, and a value of the wrong kind is ignored.
    pub fn set(self, options: &mut ShaderOptions, value: OptionValue) {
        let domain = self.domain();
        let post = &mut options.post;
        match (self, value) {
            (Self::ShadowMapSize, OptionValue::Index(i)) => {
                options.shadows.map_size = ShadowMapSize::at(i);
            },
            (Self::ShadowCascades, OptionValue::Index(i)) => {
                options.shadows.cascades = ShadowCascades::at(i);
            },
            (Self::AntiAliasing, OptionValue::Index(i)) => {
                post.anti_aliasing = AntiAliasing::at(i);
            },
            (Self::ToneMapper, OptionValue::Index(i)) => {
                post.tone_mapper = ToneMapper::at(i);
            },
            (Self::Sharpening, OptionValue::Number(v)) => {
                post.sharpening = domain.snap(v);
            },
            (Self::Bloom, OptionValue::Number(v)) => {
                post.bloom = domain.snap(v)
            },
            (Self::Saturation, OptionValue::Number(v)) => {
                post.saturation = domain.snap(v);
            },
            (Self::ExposureCompensation, OptionValue::Number(v)) => {
                post.exposure_compensation = domain.snap(v);
            },
            (Self::EyeAdaptation, OptionValue::Flag(on)) => {
                post.eye_adaptation = on;
            },
            (Self::TextureEmission, OptionValue::Flag(on)) => {
                options.lighting.emission = on;
            },
            (Self::SoftShadows, OptionValue::Index(i)) => {
                options.shadows.soft_shadows = SoftShadows::at(i);
            },
            (Self::Occlusion, OptionValue::Index(i)) => {
                options.lighting.occlusion = Occlusion::at(i);
            },
            (Self::ColoredLight, OptionValue::Index(i)) => {
                options.lighting.colored_light = ColoredLight::at(i);
            },
            (Self::LocalShadows, OptionValue::Flag(on)) => {
                options.lighting.local_shadows = on;
            },
            (Self::HeldLight, OptionValue::Flag(on)) => {
                options.lighting.held_light = on;
            },
            (Self::TerrainLighting, OptionValue::Index(i)) => {
                options.lighting.terrain = super::TerrainLighting::at(i);
            },
            (Self::AmbientModel, OptionValue::Flag(on)) => {
                options.lighting.ambient = on;
            },
            (Self::CaveBrightness, OptionValue::Number(v)) => {
                options.lighting.cave_brightness = domain.snap(v);
            },
            (Self::RenderScale, OptionValue::Number(v)) => {
                post.render_scale = domain.snap(v);
            },
            (Self::CaveFog, OptionValue::Flag(on)) => {
                options.atmosphere.cave_fog = on;
            },
            (Self::MorningMist, OptionValue::Flag(on)) => {
                options.atmosphere.morning_mist = on;
            },
            (Self::SunGlow, OptionValue::Flag(on)) => {
                options.atmosphere.sun_glow = on;
            },
            (Self::Horizon, OptionValue::Index(i)) => {
                options.atmosphere.horizon = HorizonDistance::at(i);
            },
            (Self::Clouds, OptionValue::Index(i)) => {
                options.atmosphere.clouds = CloudQuality::at(i);
            },
            (Self::LightShafts, OptionValue::Index(i)) => {
                options.atmosphere.light_shafts = ShaftQuality::at(i);
            },
            (Self::FogDensity, OptionValue::Number(v)) => {
                options.atmosphere.fog_density = domain.snap(v);
            },
            (Self::WaterDetail, OptionValue::Flag(on)) => {
                options.water.detail = on;
            },
            (Self::WaterCaustics, OptionValue::Flag(on)) => {
                options.water.caustics = on;
            },
            (Self::WaterReflections, OptionValue::Index(i)) => {
                options.water.reflections = WaterReflections::at(i);
            },
            _ => {},
        }
    }
}

impl OptionDomain {
    /// Clamps `value` into a range domain and snaps it to the step; other domains return it
    /// unchanged. Snapping divides a whole number of steps by the steps per unit, so a
    /// snapped 0.3 is bit-identical to the literal `0.3` the presets use.
    fn snap(&self, value: f32) -> f32 {
        let Self::Range { range, step } = self else {
            return value;
        };
        let per_unit = (1.0 / step).round();
        let snapped = (value * per_unit).round() / per_unit;
        snapped.clamp(*range.start(), *range.end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShaderProfile;

    /// Each preset's value of each option survives a write into another preset and a read.
    #[test]
    fn every_option_round_trips() {
        for profile in ShaderProfile::ALL {
            let source = profile.options();
            for option in ShaderOption::ALL {
                let mut target = ShaderProfile::Low.options();
                option.set(&mut target, option.get(&source));
                assert_eq!(
                    option.get(&target),
                    option.get(&source),
                    "{profile:?} {option:?}"
                );
            }
        }
    }

    /// Numbers clamp into the range and snap to the step; indices wrap.
    #[test]
    fn set_clamps_and_snaps() {
        let mut options = ShaderProfile::Low.options();
        let exposure = ShaderOption::ExposureCompensation;
        exposure.set(&mut options, OptionValue::Number(5.0));
        assert_eq!(exposure.get(&options), OptionValue::Number(2.0));
        exposure.set(&mut options, OptionValue::Number(0.3));
        assert_eq!(exposure.get(&options), OptionValue::Number(0.25));
        let bloom = ShaderOption::Bloom;
        bloom.set(&mut options, OptionValue::Number(0.33));
        assert_eq!(bloom.get(&options), OptionValue::Number(0.35));
        ShaderOption::AntiAliasing.set(&mut options, OptionValue::Index(5));
        assert_eq!(options.post.anti_aliasing, AntiAliasing::Smaa);
        // A value of the wrong kind leaves the option alone.
        bloom.set(&mut options, OptionValue::Flag(true));
        assert_eq!(bloom.get(&options), OptionValue::Number(0.35));
        let density = ShaderOption::FogDensity;
        density.set(&mut options, OptionValue::Number(5.0));
        assert_eq!(density.get(&options), OptionValue::Number(2.0));
        density.set(&mut options, OptionValue::Number(1.33));
        assert_eq!(density.get(&options), OptionValue::Number(1.35));
        let scale = ShaderOption::RenderScale;
        scale.set(&mut options, OptionValue::Number(0.1));
        assert_eq!(scale.get(&options), OptionValue::Number(0.5));
        ShaderOption::LightShafts.set(&mut options, OptionValue::Index(5));
        assert_eq!(options.atmosphere.light_shafts, ShaftQuality::Low);
        ShaderOption::WaterReflections.set(&mut options, OptionValue::Index(4));
        assert_eq!(options.water.reflections, WaterReflections::Low);
        let cave = ShaderOption::CaveBrightness;
        cave.set(&mut options, OptionValue::Number(3.0));
        assert_eq!(cave.get(&options), OptionValue::Number(2.0));
        cave.set(&mut options, OptionValue::Number(0.33));
        assert_eq!(cave.get(&options), OptionValue::Number(0.35));
        ShaderOption::Occlusion.set(&mut options, OptionValue::Index(4));
        assert_eq!(options.lighting.occlusion, crate::Occlusion::Low);
        ShaderOption::SoftShadows.set(&mut options, OptionValue::Index(3));
        assert_eq!(options.shadows.soft_shadows, crate::SoftShadows::Large);
        ShaderOption::ColoredLight.set(&mut options, OptionValue::Index(2));
        assert_eq!(options.lighting.colored_light, crate::ColoredLight::Far);
        ShaderOption::HeldLight.set(&mut options, OptionValue::Flag(false));
        assert!(!options.lighting.held_light);
        ShaderOption::AmbientModel.set(&mut options, OptionValue::Flag(true));
        assert!(options.lighting.ambient);
    }
}
