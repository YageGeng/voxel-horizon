//! Water options: the surface optics, caustics and reflections.

use bevy::pbr::ScreenSpaceTransmission;
use bevy::prelude::*;

use super::Choices;
use crate::WaterCaustics;

/// How water surfaces mirror their surroundings.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum WaterReflections {
    /// Only the sky.
    #[default]
    Sky,
    /// Terrain on screen, marched in a few steps.
    Low,
    /// Terrain on screen, marched in more, finer steps.
    High,
}

impl Choices for WaterReflections {
    const ALL: &'static [Self] = &[Self::Sky, Self::Low, Self::High];
}

impl WaterReflections {
    /// Screen-space steps marched per reflected ray; zero mirrors only the sky.
    #[must_use]
    pub const fn steps(self) -> u32 {
        match self {
            Self::Sky => 0,
            Self::Low => 16,
            Self::High => 24,
        }
    }
}

/// How water surfaces and the light under them are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default)]
pub struct WaterOptions {
    /// Ripples, refraction and shore foam, which read a copy of the scene behind the water.
    /// Caustics and screen-space reflections need it.
    pub detail: bool,
    /// Bright patterns rippled sunlight casts on shallow beds and underwater surfaces.
    pub caustics: bool,
    /// What water surfaces mirror.
    pub reflections: WaterReflections,
}

impl Default for WaterOptions {
    /// The low preset's water, the cheapest fallback for keys a file leaves out.
    fn default() -> Self {
        super::ShaderProfile::Low.options().water
    }
}

impl WaterOptions {
    /// Copies of the opaque scene Bevy takes per frame for water optics: one, before water
    /// and glass draw.
    pub const COPY_STEPS: usize = 1;

    /// Gives `camera` the scene color copy and the underwater caustics these options need,
    /// or takes them away. `transmission` and `caustics` are what the camera has now;
    /// components that already match are left untouched.
    pub(crate) fn apply_camera(
        &self,
        camera: Entity,
        transmission: Option<&ScreenSpaceTransmission>,
        caustics: Option<&WaterCaustics>,
        commands: &mut Commands<'_, '_>,
    ) {
        let copy = self.detail.then_some(Self::COPY_STEPS);
        let lit = self.detail && self.caustics;
        if transmission.map(|t| t.steps) == copy && caustics.is_some() == lit {
            return;
        }
        let mut entity = commands.entity(camera);
        match copy {
            Some(steps) => {
                entity.insert(ScreenSpaceTransmission { steps, ..default() })
            },
            None => entity.remove::<ScreenSpaceTransmission>(),
        };
        if lit {
            entity.insert(WaterCaustics);
        } else {
            entity.remove::<WaterCaustics>();
        }
        tracing::info!("camera {} water optics now {:?}", camera, self);
    }
}
