//! Atmosphere options: the fog layers, light shafts and fog density.

use std::ops::RangeInclusive;

use bevy::prelude::*;
use typed_builder::TypedBuilder;

use super::Choices;
use crate::LightShafts;

/// How many steps light shafts march through the sun's shadow per half-resolution pixel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ShaftQuality {
    /// No light shafts.
    #[default]
    Off,
    /// Eight steps.
    Low,
    /// Twelve steps.
    Medium,
    /// Sixteen steps.
    High,
}

impl Choices for ShaftQuality {
    const ALL: &'static [Self] =
        &[Self::Off, Self::Low, Self::Medium, Self::High];
}

impl ShaftQuality {
    /// Steps marched per pixel; zero turns the pass off.
    #[must_use]
    pub const fn steps(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Low => 8,
            Self::Medium => 12,
            Self::High => 16,
        }
    }
}

/// Fog and light scattering in the air around the world.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
#[reflect(Default)]
pub struct AtmosphereOptions {
    /// Dark fog deep in enclosed caves, tinted warm around lamps.
    pub cave_fog: bool,
    /// Low mist in valleys and over water around sunrise, and a light mist at night.
    pub morning_mist: bool,
    /// Fog brightens toward the sun; light shafts replace it when they are on.
    pub sun_glow: bool,
    /// Sunlight beams through gaps in leaves and terrain.
    pub light_shafts: ShaftQuality,
    /// Multiplier on the density of haze and mist.
    pub fog_density: f32,
}

impl Default for AtmosphereOptions {
    /// The low preset's atmosphere, the cheapest fallback for keys a file leaves out.
    fn default() -> Self {
        super::ShaderProfile::Low.options().atmosphere
    }
}

impl AtmosphereOptions {
    /// Fog density range.
    pub const FOG_DENSITY: RangeInclusive<f32> = 0.5..=2.0;

    /// Gives `camera` light shafts of this quality's steps, or takes them away when off.
    /// `current` is what the camera has now; an unchanged setting leaves it untouched.
    pub(crate) fn apply_shafts(
        &self,
        camera: Entity,
        current: Option<&LightShafts>,
        commands: &mut Commands<'_, '_>,
    ) {
        let steps = self.light_shafts.steps();
        let wanted = (steps > 0).then_some(LightShafts { steps });
        if current == wanted.as_ref() {
            return;
        }
        let mut entity = commands.entity(camera);
        match wanted {
            Some(shafts) => entity.insert(shafts),
            None => entity.remove::<LightShafts>(),
        };
        tracing::info!(
            "camera {} light shafts now {:?}",
            camera,
            self.light_shafts
        );
    }
}
