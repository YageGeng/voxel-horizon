//! Cloud integration, precipitation density, light shafts and fog layers.

use std::ops::RangeInclusive;

use bevy::prelude::*;
use typed_builder::TypedBuilder;

use super::Choices;
use crate::LightShafts;

/// Radius of the natural skyline, independent of the simulation and network radii.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum HorizonDistance {
    Off,
    #[default]
    Short,
    Medium,
    Long,
    VeryLong,
}

impl Choices for HorizonDistance {
    const ALL: &'static [Self] = &[
        Self::Off,
        Self::Short,
        Self::Medium,
        Self::Long,
        Self::VeryLong,
    ];
}

impl HorizonDistance {
    /// The furthest visible surface in block units; terrain streams an apron beyond this.
    #[must_use]
    pub const fn blocks(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Short => 768,
            Self::Medium => 1024,
            Self::Long => 1536,
            Self::VeryLong => 2048,
        }
    }
}

/// Scale cloud sampling and visible particles independently of simulated weather.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum CloudQuality {
    /// A single projected sheet, useful on integrated GPUs.
    #[default]
    Flat,
    /// Coarse volume without the finest noise octave.
    Low,
    /// Layered cloud banks with wind-sheared edges.
    High,
    /// Fine integration at low sun angles and inside the cloud layer.
    Ultra,
}

impl Choices for CloudQuality {
    const ALL: &'static [Self] =
        &[Self::Flat, Self::Low, Self::High, Self::Ultra];
}

impl CloudQuality {
    /// The sky pass integrates these many samples along each view ray.
    #[must_use]
    pub const fn steps(self) -> u32 {
        match self {
            Self::Flat => 1,
            Self::Low => 4,
            Self::High => 12,
            Self::Ultra => 20,
        }
    }

    /// A deterministic prefix of the shared particle field keeps drops in place on quality changes.
    #[must_use]
    pub const fn particles(self) -> usize {
        match self {
            Self::Flat => 1350,
            Self::Low => 2200,
            Self::High => 3700,
            Self::Ultra => 5400,
        }
    }
}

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
    /// Sampling cost of sky clouds and local precipitation.
    #[builder(default)]
    pub clouds: CloudQuality,
    /// Render simplified mountains and forests outside the editable voxel radius.
    #[builder(default)]
    pub horizon: HorizonDistance,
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
