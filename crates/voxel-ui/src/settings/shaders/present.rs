//! How each shader option appears on the settings screen: its category, text and number
//! format. Values, ranges and steps live with the options in `voxel-render`.

use voxel_render::ShaderOption;

/// A tab of the shader settings screen, like the sub-screens of Iris's shader options.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShaderCategory {
    /// Shadows and light the voxel shaders add.
    Lighting,
    /// Fog layers and light shafts.
    Atmosphere,
    /// Water optics, caustics and reflections.
    Water,
    /// Anti-aliasing, bloom, exposure and grading.
    Post,
}

impl ShaderCategory {
    /// Tabs in screen order.
    pub(crate) const ALL: [Self; 4] =
        [Self::Lighting, Self::Atmosphere, Self::Water, Self::Post];

    /// Translation key of the tab's name.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Lighting => "settings.shader.category.lighting",
            Self::Atmosphere => "settings.shader.category.atmosphere",
            Self::Water => "settings.shader.category.water",
            Self::Post => "settings.shader.category.post",
        }
    }
}

/// How a slider's number reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NumberFormat {
    /// `50%`.
    Percent,
    /// `+0.50 EV`.
    Ev,
    /// `1.00`.
    Ratio,
}

impl NumberFormat {
    /// `value` written in this format.
    pub(crate) fn show(self, value: f32) -> String {
        match self {
            Self::Percent => format!("{:.0}%", value * 100.),
            Self::Ev => format!("{value:+.2} EV"),
            Self::Ratio => format!("{value:.2}"),
        }
    }
}

/// The settings screen's view of a shader option.
pub(crate) trait ShaderPresentation {
    /// The tab the option is listed under.
    fn category(self) -> ShaderCategory;
    /// Translation key of the option's name.
    fn key(self) -> &'static str;
    /// Translation key of what the option does and roughly what it costs.
    fn description(self) -> &'static str;
    /// Translation keys of a choice option's values, in index order; empty otherwise.
    fn choice_keys(self) -> &'static [&'static str];
    /// How a slider option's number reads.
    fn format(self) -> NumberFormat;
}

impl ShaderPresentation for ShaderOption {
    /// Lighting for shadow, emission, occlusion and block light options, atmosphere for fog
    /// and light shafts, water for the water surface, post-processing for the rest.
    fn category(self) -> ShaderCategory {
        match self {
            Self::ShadowMapSize
            | Self::ShadowCascades
            | Self::SoftShadows
            | Self::TextureEmission
            | Self::AmbientModel
            | Self::Occlusion
            | Self::ColoredLight
            | Self::HeldLight
            | Self::LocalShadows
            | Self::TerrainLighting
            | Self::CaveBrightness => ShaderCategory::Lighting,
            Self::CaveFog
            | Self::MorningMist
            | Self::SunGlow
            | Self::Clouds
            | Self::Horizon
            | Self::LightShafts
            | Self::FogDensity => ShaderCategory::Atmosphere,
            Self::WaterDetail
            | Self::WaterCaustics
            | Self::WaterReflections => ShaderCategory::Water,
            Self::AntiAliasing
            | Self::Sharpening
            | Self::Bloom
            | Self::EyeAdaptation
            | Self::ExposureCompensation
            | Self::ToneMapper
            | Self::Saturation
            | Self::RenderScale => ShaderCategory::Post,
        }
    }

    /// `settings.shader.<option>`.
    fn key(self) -> &'static str {
        match self {
            Self::ShadowMapSize => "settings.shader.shadow_map_size",
            Self::ShadowCascades => "settings.shader.shadow_cascades",
            Self::TextureEmission => "settings.shader.texture_emission",
            Self::SoftShadows => "settings.shader.soft_shadows",
            Self::Occlusion => "settings.shader.occlusion",
            Self::ColoredLight => "settings.shader.colored_light",
            Self::HeldLight => "settings.shader.held_light",
            Self::LocalShadows => "settings.shader.local_shadows",
            Self::TerrainLighting => "settings.shader.terrain_light",
            Self::AmbientModel => "settings.shader.ambient_model",
            Self::CaveBrightness => "settings.shader.cave_brightness",
            Self::AntiAliasing => "settings.shader.anti_aliasing",
            Self::Sharpening => "settings.shader.sharpening",
            Self::Bloom => "settings.shader.bloom",
            Self::EyeAdaptation => "settings.shader.eye_adaptation",
            Self::ExposureCompensation => {
                "settings.shader.exposure_compensation"
            },
            Self::ToneMapper => "settings.shader.tone_mapper",
            Self::Saturation => "settings.shader.saturation",
            Self::CaveFog => "settings.shader.cave_fog",
            Self::MorningMist => "settings.shader.morning_mist",
            Self::SunGlow => "settings.shader.sun_glow",
            Self::Horizon => "settings.shader.horizon",
            Self::Clouds => "settings.shader.clouds",
            Self::LightShafts => "settings.shader.light_shafts",
            Self::FogDensity => "settings.shader.fog_density",
            Self::RenderScale => "settings.shader.render_scale",
            Self::WaterDetail => "settings.shader.water_detail",
            Self::WaterCaustics => "settings.shader.water_caustics",
            Self::WaterReflections => "settings.shader.water_reflections",
        }
    }

    /// `settings.shader.<option>.desc`.
    fn description(self) -> &'static str {
        match self {
            Self::ShadowMapSize => "settings.shader.shadow_map_size.desc",
            Self::ShadowCascades => "settings.shader.shadow_cascades.desc",
            Self::TextureEmission => "settings.shader.texture_emission.desc",
            Self::SoftShadows => "settings.shader.soft_shadows.desc",
            Self::Occlusion => "settings.shader.occlusion.desc",
            Self::ColoredLight => "settings.shader.colored_light.desc",
            Self::HeldLight => "settings.shader.held_light.desc",
            Self::LocalShadows => "settings.shader.local_shadows.desc",
            Self::TerrainLighting => "settings.shader.terrain_light.desc",
            Self::AmbientModel => "settings.shader.ambient_model.desc",
            Self::CaveBrightness => "settings.shader.cave_brightness.desc",
            Self::AntiAliasing => "settings.shader.anti_aliasing.desc",
            Self::Sharpening => "settings.shader.sharpening.desc",
            Self::Bloom => "settings.shader.bloom.desc",
            Self::EyeAdaptation => "settings.shader.eye_adaptation.desc",
            Self::ExposureCompensation => {
                "settings.shader.exposure_compensation.desc"
            },
            Self::ToneMapper => "settings.shader.tone_mapper.desc",
            Self::Saturation => "settings.shader.saturation.desc",
            Self::CaveFog => "settings.shader.cave_fog.desc",
            Self::MorningMist => "settings.shader.morning_mist.desc",
            Self::SunGlow => "settings.shader.sun_glow.desc",
            Self::Horizon => "settings.shader.horizon.desc",
            Self::Clouds => "settings.shader.clouds.desc",
            Self::LightShafts => "settings.shader.light_shafts.desc",
            Self::FogDensity => "settings.shader.fog_density.desc",
            Self::RenderScale => "settings.shader.render_scale.desc",
            Self::WaterDetail => "settings.shader.water_detail.desc",
            Self::WaterCaustics => "settings.shader.water_caustics.desc",
            Self::WaterReflections => "settings.shader.water_reflections.desc",
        }
    }

    /// `settings.shader.<option>.<value>` for each choice, in the options' index order.
    fn choice_keys(self) -> &'static [&'static str] {
        match self {
            Self::ShadowMapSize => &[
                "settings.shader.shadow_map_size.1024",
                "settings.shader.shadow_map_size.2048",
                "settings.shader.shadow_map_size.4096",
            ],
            Self::ShadowCascades => &[
                "settings.shader.shadow_cascades.two",
                "settings.shader.shadow_cascades.four",
            ],
            Self::AntiAliasing => &[
                "settings.shader.anti_aliasing.off",
                "settings.shader.anti_aliasing.smaa",
                "settings.shader.anti_aliasing.msaa4",
                "settings.shader.anti_aliasing.taa",
            ],
            Self::ToneMapper => &[
                "settings.shader.tone_mapper.aces",
                "settings.shader.tone_mapper.agx",
                "settings.shader.tone_mapper.tony_mc_mapface",
            ],
            Self::Horizon => &[
                "settings.shader.horizon.off",
                "settings.shader.horizon.short",
                "settings.shader.horizon.medium",
                "settings.shader.horizon.long",
                "settings.shader.horizon.very_long",
            ],
            Self::TerrainLighting => &[
                "settings.shader.terrain_light.lambert",
                "settings.shader.terrain_light.blinn_phong",
                "settings.shader.terrain_light.ashikhmin",
            ],
            Self::Clouds => &[
                "settings.shader.clouds.flat",
                "settings.shader.clouds.low",
                "settings.shader.clouds.high",
                "settings.shader.clouds.ultra",
            ],
            Self::LightShafts => &[
                "settings.shader.light_shafts.off",
                "settings.shader.light_shafts.low",
                "settings.shader.light_shafts.medium",
                "settings.shader.light_shafts.high",
            ],
            Self::SoftShadows => &[
                "settings.shader.soft_shadows.off",
                "settings.shader.soft_shadows.small",
                "settings.shader.soft_shadows.medium",
                "settings.shader.soft_shadows.large",
            ],
            Self::Occlusion => &[
                "settings.shader.occlusion.off",
                "settings.shader.occlusion.low",
                "settings.shader.occlusion.high",
            ],
            Self::ColoredLight => &[
                "settings.shader.colored_light.off",
                "settings.shader.colored_light.near",
                "settings.shader.colored_light.far",
            ],
            Self::WaterReflections => &[
                "settings.shader.water_reflections.sky",
                "settings.shader.water_reflections.low",
                "settings.shader.water_reflections.high",
            ],
            Self::Sharpening
            | Self::Bloom
            | Self::TextureEmission
            | Self::AmbientModel
            | Self::HeldLight
            | Self::LocalShadows
            | Self::CaveBrightness
            | Self::EyeAdaptation
            | Self::ExposureCompensation
            | Self::Saturation
            | Self::CaveFog
            | Self::MorningMist
            | Self::SunGlow
            | Self::FogDensity
            | Self::RenderScale
            | Self::WaterDetail
            | Self::WaterCaustics => &[],
        }
    }

    /// EV for exposure compensation, a plain ratio for saturation, percent otherwise.
    fn format(self) -> NumberFormat {
        match self {
            Self::ExposureCompensation => NumberFormat::Ev,
            Self::Saturation => NumberFormat::Ratio,
            _ => NumberFormat::Percent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_render::{OptionDomain, ShaderProfile};

    /// Every option has a tab, and every choice option names each of its values.
    #[test]
    fn every_option_is_presented() {
        for option in ShaderOption::ALL {
            assert!(ShaderCategory::ALL.contains(&option.category()));
            if let OptionDomain::Choices(count) = option.domain() {
                assert_eq!(option.choice_keys().len(), count, "{option:?}");
            }
        }
        let options = ShaderProfile::High.options();
        assert!(matches!(
            ShaderOption::Bloom.get(&options),
            voxel_render::OptionValue::Number(_)
        ));
        assert_eq!(NumberFormat::Ev.show(0.5), "+0.50 EV");
        assert_eq!(NumberFormat::Percent.show(0.35), "35%");
    }
}
