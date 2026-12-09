//! Sun shadow map options.

use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap,
};
use bevy::prelude::*;

use super::Choices;

/// Side of each directional shadow map, in texels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ShadowMapSize {
    /// 1024 × 1024 texels.
    #[default]
    S1024,
    /// 2048 × 2048 texels.
    S2048,
    /// 4096 × 4096 texels.
    S4096,
}

impl Choices for ShadowMapSize {
    const ALL: &'static [Self] = &[Self::S1024, Self::S2048, Self::S4096];
}

impl ShadowMapSize {
    /// The map's side in texels.
    #[must_use]
    pub(crate) const fn texels(self) -> usize {
        match self {
            Self::S1024 => 1024,
            Self::S2048 => 2048,
            Self::S4096 => 4096,
        }
    }
}

/// How many cascades split the sun's shadow reach.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ShadowCascades {
    /// Two cascades.
    #[default]
    Two,
    /// Four cascades.
    Four,
}

impl Choices for ShadowCascades {
    const ALL: &'static [Self] = &[Self::Two, Self::Four];
}

impl ShadowCascades {
    /// The number of cascades.
    #[must_use]
    pub(crate) const fn count(self) -> usize {
        match self {
            Self::Two => 2,
            Self::Four => 4,
        }
    }
}

/// The sun's shadow budget.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default)]
pub struct ShadowOptions {
    /// Shadow map side.
    pub map_size: ShadowMapSize,
    /// Cascade count.
    pub cascades: ShadowCascades,
}

impl Default for ShadowOptions {
    /// The low preset's shadows, the cheapest fallback for keys a file leaves out.
    fn default() -> Self {
        super::ShaderProfile::Low.options().shadows
    }
}

impl ShadowOptions {
    /// Blocks of sunlight the cascades cover, whatever their count.
    const REACH: f32 = 160.;

    /// Cascades covering the sun's reach with this option's count.
    #[must_use]
    pub(crate) fn cascade_config(self) -> CascadeShadowConfig {
        CascadeShadowConfigBuilder {
            num_cascades: self.cascades.count(),
            maximum_distance: Self::REACH,
            ..default()
        }
        .build()
    }

    /// Sizes the directional shadow atlas, writing only when the size changes.
    pub(crate) fn apply_map(self, mut map: Mut<'_, DirectionalLightShadowMap>) {
        let size = self.map_size.texels();
        if map.size != size {
            map.size = size;
            tracing::info!("sun shadow maps now {}px", size);
        }
    }

    /// Splits a sun's shadows into this option's cascades, writing only when they change.
    pub(crate) fn apply_sun(self, mut cascades: Mut<'_, CascadeShadowConfig>) {
        let wanted = self.cascade_config();
        if cascades.bounds != wanted.bounds {
            *cascades = wanted;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both cascade counts keep the sun's 160-block shadow reach.
    #[test]
    fn cascade_config_keeps_the_sun_reach() {
        for cascades in ShadowCascades::ALL {
            let config = ShadowOptions {
                map_size: ShadowMapSize::S2048,
                cascades: *cascades,
            }
            .cascade_config();
            assert_eq!(config.bounds.last(), Some(&160.));
            assert_eq!(config.bounds.len(), cascades.count());
        }
    }
}
