//! Texture animation, opacity and mip filtering from optional `*.png.mcmeta` files.

use std::collections::BTreeMap;

use serde::Deserialize;

/// A `*.png.mcmeta` file.
#[derive(Clone, Debug, Deserialize)]
pub struct McMeta {
    /// Animation settings; absent for still textures.
    pub animation: Option<AnimationMeta>,
    /// Optional alpha multiplier in 255ths, applied before building mipmaps.
    #[serde(rename = "horizon:opacity")]
    pub opacity: Option<u8>,
    /// Preserves the silhouette at the renderer's half-alpha cutoff when filtering this texture.
    #[serde(default, rename = "horizon:preserve_alpha_coverage")]
    pub preserve_alpha_coverage: bool,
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
