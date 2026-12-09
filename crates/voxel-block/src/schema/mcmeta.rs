//! Texture animation, opacity and mip filtering from optional `*.png.mcmeta` files.

use std::collections::BTreeMap;

use serde::Deserialize;
use typed_builder::TypedBuilder;

/// A `*.png.mcmeta` file.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
pub struct McMeta {
    /// Animation settings; absent for still textures.
    #[builder(default, setter(strip_option))]
    pub animation: Option<AnimationMeta>,
    /// Optional alpha multiplier in 255ths, applied before building mipmaps.
    #[serde(rename = "horizon:opacity")]
    #[builder(default, setter(strip_option))]
    pub opacity: Option<u8>,
    /// Preserves the silhouette at the renderer's half-alpha cutoff when filtering this texture.
    #[serde(default, rename = "horizon:preserve_alpha_coverage")]
    #[builder(default)]
    pub preserve_alpha_coverage: bool,
    /// Light the texture's bright texels give off on their own; absent for unlit textures.
    #[serde(rename = "horizon:emission")]
    #[builder(default, setter(strip_option))]
    pub emission: Option<EmissionMeta>,
}

/// Emission of a texture's bright texels, such as a torch's flame. Texels fade in from
/// `threshold` to `threshold + 0.15` of their brightest channel, so darker parts of the same
/// texture (the stick) stay unlit.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct EmissionMeta {
    /// Added light at full mask, as a multiple of the texel's color at EV 13.
    pub strength: f32,
    /// Brightest-channel value in linear light, 0 to 1 (after sRGB decoding, so 0.5 is about
    /// sRGB 188), where texels start to glow; they reach full strength 0.15 above it
    /// (`EMISSION_FADE` in `voxel.wesl`).
    pub threshold: f32,
}

/// Animation settings of a vertical frame strip.
#[derive(Clone, Debug, Deserialize)]
pub struct AnimationMeta {
    /// Ticks (50 ms) per frame.
    #[serde(default = "default_frametime")]
    pub frametime: u32,
    /// Fields this engine does not support (`frames`, `interpolate`, ...).
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// MC's default frame time: one tick.
const fn default_frametime() -> u32 {
    1
}

impl AnimationMeta {
    /// Milliseconds per MC tick.
    const TICK_MS: u32 = 50;

    /// Frame length in milliseconds.
    #[must_use]
    pub fn frame_ms(&self) -> u32 {
        self.frametime.saturating_mul(AnimationMeta::TICK_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// mcmeta keeps unsupported animation fields for the warning.
    #[test]
    fn mcmeta_collects_unsupported_fields() {
        let m = McMeta::from_json(
            r#"{"animation":{"frametime":2,"interpolate":true}}"#,
        )
        .unwrap();
        let a = m.animation.unwrap();
        assert_eq!(a.frametime, 2);
        assert!(a.other.contains_key("interpolate"));
    }

    /// Emission lives under the engine's own key and is absent by default.
    #[test]
    fn emission_reads_the_horizon_key() {
        let m = McMeta::from_json(
            r#"{"horizon:emission":{"strength":6.0,"threshold":0.55}}"#,
        )
        .unwrap();
        let emission = m.emission.unwrap();
        assert!((emission.strength - 6.0).abs() < 1e-6);
        assert!((emission.threshold - 0.55).abs() < 1e-6);
        assert!(McMeta::from_json("{}").unwrap().emission.is_none());
    }

    /// frametime is in ticks of 50 ms and defaults to one tick.
    #[test]
    fn frametime_ticks_become_milliseconds() {
        let ms = |src: &str| {
            McMeta::from_json(src)
                .unwrap()
                .animation
                .unwrap()
                .frame_ms()
        };
        assert_eq!(ms(r#"{"animation":{"frametime":3}}"#), 150);
        assert_eq!(ms(r#"{"animation":{}}"#), 50);
    }
}
