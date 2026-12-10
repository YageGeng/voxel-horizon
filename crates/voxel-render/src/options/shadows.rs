//! Sun shadow map options.

use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap,
    ShadowFilteringMethod,
};
use bevy::prelude::*;

use super::{AntiAliasing, Choices};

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

/// How far sun shadows soften away from their casters, with Bevy's percentage-closer soft
/// shadows. Bevy picks that path per light, for every view, and it needs temporal
/// anti-aliasing to hide its noise, so it applies only while TAA is on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum SoftShadows {
    /// Filtered hard shadows.
    #[default]
    Off,
    /// A small light: penumbrae stay narrow.
    Small,
    /// A medium light.
    Medium,
    /// A large light: penumbrae widen fastest.
    Large,
}

impl Choices for SoftShadows {
    const ALL: &'static [Self] =
        &[Self::Off, Self::Small, Self::Medium, Self::Large];
}

impl SoftShadows {
    /// The sun's `soft_shadow_size`; none while off. Bevy scales the blur by each cascade's
    /// depth range, so these are not block widths: with the game's cascades a caster 10
    /// blocks up casts a penumbra of about 0.03 blocks per unit, and below about 3 the blur
    /// stays at Bevy's half-texel floor.
    #[must_use]
    pub const fn size(self) -> Option<f32> {
        match self {
            Self::Off => None,
            Self::Small => Some(5.0),
            Self::Medium => Some(10.0),
            Self::Large => Some(20.0),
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
    /// Penumbra softening, under TAA only.
    pub soft_shadows: SoftShadows,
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

    /// The sun's soft shadow size under `anti_aliasing`. Bevy picks the PCSS path per light,
    /// for every view, and only TAA hides its noise, so it is set only while the world
    /// cameras, which share the anti-aliasing option, run TAA.
    #[must_use]
    pub(crate) fn soft_size(self, anti_aliasing: AntiAliasing) -> Option<f32> {
        self.soft_shadows
            .size()
            .filter(|_| anti_aliasing == AntiAliasing::Taa)
    }

    /// The shadow filtering world cameras use under `anti_aliasing`: temporal while the sun
    /// casts soft shadows, Gaussian otherwise, as before soft shadows existed.
    #[must_use]
    pub(crate) fn filtering(
        self,
        anti_aliasing: AntiAliasing,
    ) -> ShadowFilteringMethod {
        if self.soft_size(anti_aliasing).is_some() {
            ShadowFilteringMethod::Temporal
        } else {
            ShadowFilteringMethod::Gaussian
        }
    }

    /// Splits a sun's shadows into this option's cascades and sizes its soft shadows for
    /// `anti_aliasing`, writing only what changes.
    pub(crate) fn apply_sun(
        self,
        mut cascades: Mut<'_, CascadeShadowConfig>,
        mut sun: Mut<'_, DirectionalLight>,
        anti_aliasing: AntiAliasing,
    ) {
        let wanted = self.cascade_config();
        if cascades.bounds != wanted.bounds {
            *cascades = wanted;
        }
        let soft = self.soft_size(anti_aliasing);
        if sun.soft_shadow_size != soft {
            sun.soft_shadow_size = soft;
            tracing::info!("sun soft shadow size now {:?}", soft);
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
                soft_shadows: SoftShadows::Off,
            }
            .cascade_config();
            assert_eq!(config.bounds.last(), Some(&160.));
            assert_eq!(config.bounds.len(), cascades.count());
        }
    }
}
