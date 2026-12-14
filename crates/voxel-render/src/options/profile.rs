//! The four shader presets and the one the adapter suggests.

use std::str::FromStr;

use bevy::prelude::*;
use wgpu_types::DeviceType;

use super::{
    AntiAliasing, AtmosphereOptions, CloudQuality, ColoredLight,
    HorizonDistance, LightingOptions, Occlusion, PostOptions, ShaderOptions,
    ShadowCascades, ShadowMapSize, ShadowOptions, ShaftQuality, SoftShadows,
    ToneMapper, WaterOptions, WaterReflections,
};

/// A complete set of shader options, from integrated GPUs to the most capable cards.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ShaderProfile {
    /// For integrated GPUs: native pixels, 1024-texel maps in two cascades, and no texture
    /// emission or eye adaptation, whose per-fragment light costs integrated GPUs about 9%.
    Low,
    /// MSAA ×4, 2048-texel maps in four cascades, natural bloom, texture emission and eye
    /// adaptation.
    Medium,
    /// Temporal anti-aliasing with sharpening.
    #[default]
    High,
    /// High with the largest shadow maps.
    Ultra,
}

impl ShaderProfile {
    /// All presets from cheapest to richest.
    pub const ALL: [Self; 4] =
        [Self::Low, Self::Medium, Self::High, Self::Ultra];

    /// This preset's options.
    #[must_use]
    pub fn options(self) -> ShaderOptions {
        let (map_size, cascades, anti_aliasing, sharpening, bloom) = match self
        {
            Self::Low => (
                ShadowMapSize::S1024,
                ShadowCascades::Two,
                AntiAliasing::Off,
                0.0,
                0.0,
            ),
            // Multisampling cost the medium preset 2.5 ms at 3200 × 2000; SMAA costs under 1.
            Self::Medium => (
                ShadowMapSize::S2048,
                ShadowCascades::Four,
                AntiAliasing::Smaa,
                0.0,
                0.5,
            ),
            Self::High => (
                ShadowMapSize::S2048,
                ShadowCascades::Four,
                AntiAliasing::Taa,
                0.3,
                0.5,
            ),
            Self::Ultra => (
                ShadowMapSize::S2048,
                ShadowCascades::Four,
                AntiAliasing::Taa,
                0.3,
                0.5,
            ),
        };
        let rich = self != Self::Low;
        let (clouds, horizon) = match self {
            Self::Low => (CloudQuality::Flat, HorizonDistance::Short),
            Self::Medium => (CloudQuality::Low, HorizonDistance::Medium),
            Self::High => (CloudQuality::High, HorizonDistance::Long),
            Self::Ultra => (CloudQuality::Ultra, HorizonDistance::VeryLong),
        };
        let light_shafts = match self {
            Self::Low | Self::Medium => ShaftQuality::Off,
            Self::High => ShaftQuality::Low,
            Self::Ultra => ShaftQuality::High,
        };
        // Screen-space reflections from the high preset; optics and caustics from medium.
        let reflections = match self {
            Self::Low | Self::Medium => WaterReflections::Sky,
            Self::High => WaterReflections::Low,
            Self::Ultra => WaterReflections::High,
        };
        // Occlusion from medium; soft shadows need TAA, which starts at high; colored light,
        // which floods a volume every frame, from high.
        let (occlusion, soft_shadows, colored_light) = match self {
            Self::Low => (Occlusion::Off, SoftShadows::Off, ColoredLight::Off),
            Self::Medium => {
                (Occlusion::Low, SoftShadows::Off, ColoredLight::Off)
            },
            Self::High => {
                (Occlusion::Low, SoftShadows::Medium, ColoredLight::Near)
            },
            Self::Ultra => {
                (Occlusion::High, SoftShadows::Large, ColoredLight::Far)
            },
        };
        ShaderOptions::builder()
            .shadows(ShadowOptions {
                map_size,
                cascades,
                soft_shadows,
            })
            .lighting(
                LightingOptions::builder()
                    .terrain(if rich {
                        super::TerrainLighting::BlinnPhong
                    } else {
                        super::TerrainLighting::Lambertian
                    })
                    .emission(rich)
                    .ambient(rich)
                    .occlusion(occlusion)
                    .colored_light(colored_light)
                    .held_light(rich)
                    .local_shadows(matches!(self, Self::High | Self::Ultra))
                    .cave_brightness(1.0)
                    .build(),
            )
            .atmosphere(
                AtmosphereOptions::builder()
                    .cave_fog(rich)
                    .morning_mist(rich)
                    .sun_glow(rich)
                    .clouds(clouds)
                    .horizon(horizon)
                    .light_shafts(light_shafts)
                    .fog_density(1.0)
                    .build(),
            )
            .post(
                PostOptions::builder()
                    .anti_aliasing(anti_aliasing)
                    .sharpening(sharpening)
                    .bloom(bloom)
                    .eye_adaptation(rich)
                    .exposure_compensation(0.0)
                    .tone_mapper(ToneMapper::Aces)
                    .saturation(1.0)
                    // Every preset renders at three quarters of native resolution: the voxel
                    // shader's cost grows with every pixel it lights, above all on the
                    // integrated GPUs the low preset serves, and the sharpened upscale, with
                    // temporal anti-aliasing from high, keeps most of the detail.
                    .render_scale(0.75)
                    .build(),
            )
            .water(WaterOptions {
                detail: rich,
                caustics: rich,
                reflections,
            })
            .build()
    }
}

impl From<DeviceType> for ShaderProfile {
    /// Integrated and software adapters start low to save bandwidth; others start high.
    fn from(device: DeviceType) -> Self {
        match device {
            DeviceType::IntegratedGpu | DeviceType::Cpu => Self::Low,
            _ => Self::High,
        }
    }
}

/// A preset name that is not one of `low`, `medium`, `high` or `ultra`.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("unknown shader preset {0:?}, expected low, medium, high or ultra")]
pub struct UnknownProfile(pub String);

impl FromStr for ShaderProfile {
    type Err = UnknownProfile;

    /// Parses a preset's name, ignoring case, as examples take it on the command line.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|profile| format!("{profile:?}").eq_ignore_ascii_case(name))
            .ok_or_else(|| UnknownProfile(name.to_owned()))
    }
}

/// The preset "automatic" resolves to on this machine; the game sets it from the adapter at
/// startup, other apps keep the high preset.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub struct AutoProfile(pub ShaderProfile);

#[cfg(test)]
mod tests {
    use super::*;

    /// Every preset holds its intended values.
    #[test]
    fn profiles_match_the_spec_table() {
        let expected = [
            (
                ShaderProfile::Low,
                ShadowMapSize::S1024,
                ShadowCascades::Two,
                AntiAliasing::Off,
                0.0,
                0.0,
                ShaftQuality::Off,
                0.75,
                WaterOptions {
                    detail: false,
                    caustics: false,
                    reflections: WaterReflections::Sky,
                },
            ),
            (
                ShaderProfile::Medium,
                ShadowMapSize::S2048,
                ShadowCascades::Four,
                AntiAliasing::Smaa,
                0.0,
                0.5,
                ShaftQuality::Off,
                0.75,
                WaterOptions {
                    detail: true,
                    caustics: true,
                    reflections: WaterReflections::Sky,
                },
            ),
            (
                ShaderProfile::High,
                ShadowMapSize::S2048,
                ShadowCascades::Four,
                AntiAliasing::Taa,
                0.3,
                0.5,
                ShaftQuality::Low,
                0.75,
                WaterOptions {
                    detail: true,
                    caustics: true,
                    reflections: WaterReflections::Low,
                },
            ),
            (
                ShaderProfile::Ultra,
                ShadowMapSize::S2048,
                ShadowCascades::Four,
                AntiAliasing::Taa,
                0.3,
                0.5,
                ShaftQuality::High,
                0.75,
                WaterOptions {
                    detail: true,
                    caustics: true,
                    reflections: WaterReflections::High,
                },
            ),
        ];
        for (
            profile,
            map,
            cascades,
            aa,
            sharpening,
            bloom,
            shafts,
            scale,
            water,
        ) in expected
        {
            let options = profile.options();
            assert_eq!(options.shadows.map_size, map, "{profile:?}");
            assert_eq!(options.shadows.cascades, cascades, "{profile:?}");
            let post = options.post;
            assert_eq!(post.anti_aliasing, aa, "{profile:?}");
            assert!((post.sharpening - sharpening).abs() < 1e-6, "{profile:?}");
            assert!((post.bloom - bloom).abs() < 1e-6, "{profile:?}");
            // The low preset keeps integrated GPUs at the old performance tier's cost.
            // Only the low preset leaves out the per-fragment emission and exposure light.
            let rich = profile != ShaderProfile::Low;
            assert_eq!(post.eye_adaptation, rich, "{profile:?}");
            assert_eq!(options.lighting.emission, rich, "{profile:?}");
            let atmosphere = options.atmosphere;
            for layer in [
                atmosphere.cave_fog,
                atmosphere.morning_mist,
                atmosphere.sun_glow,
            ] {
                assert_eq!(layer, rich, "{profile:?}");
            }
            assert_eq!(atmosphere.light_shafts, shafts, "{profile:?}");
            assert!((atmosphere.fog_density - 1.0).abs() < 1e-6, "{profile:?}");
            assert!((post.render_scale - scale).abs() < 1e-6, "{profile:?}");
            assert!(post.exposure_compensation.abs() < 1e-6, "{profile:?}");
            assert_eq!(post.tone_mapper, ToneMapper::Aces, "{profile:?}");
            assert!((post.saturation - 1.0).abs() < 1e-6, "{profile:?}");
            assert_eq!(options.water, water, "{profile:?}");
        }
        // Lighting added in the diffuse and ambient step: soft shadows need TAA, so medium,
        // which runs MSAA, keeps them off.
        for (profile, occlusion, soft, colored) in [
            (
                ShaderProfile::Low,
                Occlusion::Off,
                SoftShadows::Off,
                ColoredLight::Off,
            ),
            (
                ShaderProfile::Medium,
                Occlusion::Low,
                SoftShadows::Off,
                ColoredLight::Off,
            ),
            (
                ShaderProfile::High,
                Occlusion::Low,
                SoftShadows::Medium,
                ColoredLight::Near,
            ),
            (
                ShaderProfile::Ultra,
                Occlusion::High,
                SoftShadows::Large,
                ColoredLight::Far,
            ),
        ] {
            let options = profile.options();
            let lighting = options.lighting;
            assert_eq!(lighting.occlusion, occlusion, "{profile:?}");
            assert_eq!(options.shadows.soft_shadows, soft, "{profile:?}");
            assert_eq!(lighting.colored_light, colored, "{profile:?}");
            // Integrated GPUs keep the cheaper old cell light and no held light.
            let rich = profile != ShaderProfile::Low;
            let material = if rich {
                crate::TerrainLighting::BlinnPhong
            } else {
                crate::TerrainLighting::Lambertian
            };
            assert_eq!(lighting.terrain, material, "{profile:?}");
            assert_eq!(lighting.ambient, rich, "{profile:?}");
            assert_eq!(lighting.held_light, rich, "{profile:?}");
            assert!(
                (lighting.cave_brightness - 1.0).abs() < 1e-6,
                "{profile:?}"
            );
        }
    }

    /// Preset names parse case-insensitively, and options name the preset they equal.
    #[test]
    fn presets_parse_by_name_and_are_recognized() {
        for profile in ShaderProfile::ALL {
            let name = format!("{profile:?}").to_uppercase();
            assert_eq!(name.parse::<ShaderProfile>(), Ok(profile));
            assert_eq!(profile.options().profile(), Some(profile));
        }
        assert_eq!(
            "performance".parse::<ShaderProfile>(),
            Err(UnknownProfile("performance".into()))
        );
        let mut custom = ShaderProfile::High.options();
        custom.post.bloom = 1.0;
        assert_eq!(custom.profile(), None);
    }

    /// Integrated and software adapters start low; everything else starts high.
    #[test]
    fn adapter_picks_low_on_integrated_and_high_on_discrete() {
        for (device, profile) in [
            (DeviceType::IntegratedGpu, ShaderProfile::Low),
            (DeviceType::Cpu, ShaderProfile::Low),
            (DeviceType::DiscreteGpu, ShaderProfile::High),
            (DeviceType::VirtualGpu, ShaderProfile::High),
        ] {
            assert_eq!(ShaderProfile::from(device), profile, "{device:?}");
        }
    }
}
