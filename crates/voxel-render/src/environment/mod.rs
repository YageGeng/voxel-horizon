//! Sun, atmosphere, the night sky, the time of day and fog.

mod daylight;
mod daytime;
mod exposure;
mod fog;
mod probe;
mod sky;

use bevy::camera::Exposure;
use bevy::core_pipeline::prepass::DepthPrepass;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::light_consts::lux;
use bevy::light::{Atmosphere, AtmosphereEnvironmentMapLight};
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_component::ExtractComponent;
use voxel_assets::GameState;

pub use daylight::{Daylight, SkyLight};
pub use daytime::DayTime;
pub use exposure::EyeAdaptation;
pub use fog::{FogBuffer, TerrainFog};
pub(crate) use probe::SkyProbePlugin;
use probe::{InactiveSkyView, SkyProbeLuts};
pub(crate) use sky::SkyDome;

/// Components a world camera needs for sky, exposure and distance fog, and the game state
/// around its eye that shader effects follow, like the variables Iris gives shader packs.
///
/// Water seen from the air reads the depth of the bed behind it from the depth prepass
/// texture, which the water plugin fills once the opaque pass has drawn the terrain.
#[derive(Component, Clone, Copy, ExtractComponent)]
#[require(DepthPrepass, EyeAdaptation)]
#[extract_app(RenderApp)]
#[extract_component_sync_target((Self, InactiveSkyView, SkyProbeLuts))]
pub struct CameraEnvironment {
    /// Whether the eye is inside the rendered volume of a water block.
    pub underwater: bool,
    /// Sky and block light, 0 to 1, of the cell around the eye.
    pub eye_light: Vec2,
}

impl Default for CameraEnvironment {
    /// A dry eye in open daylight, which leaves exposure at its tuned level until the world
    /// reports the real light.
    fn default() -> Self {
        Self {
            underwater: false,
            eye_light: Vec2::new(1.0, 0.0),
        }
    }
}

impl CameraEnvironment {
    /// Planet ground the atmosphere draws below the horizon, beyond the loaded terrain. Earth's
    /// grey 0.3 shows there as a flat beige band; this pale blue makes the band nearly match
    /// the horizon sky, so terrain fading into it reads as distant haze.
    const GROUND_ALBEDO: Vec3 = Vec3::new(0.40, 0.47, 0.55);

    /// The game's planet atmosphere over `medium`; effects that bake their own sky light,
    /// such as mining fragments, use the same planet.
    #[must_use]
    pub fn atmosphere(medium: Handle<ScatteringMedium>) -> Atmosphere {
        Atmosphere {
            ground_albedo: Self::GROUND_ALBEDO,
            ..Atmosphere::earth(medium)
        }
    }

    /// The air the game's atmosphere scatters light through.
    #[must_use]
    pub fn medium() -> ScatteringMedium {
        ScatteringMedium::earth(256, 256)
    }

    /// Spawns the sun and the planet atmosphere for the world being entered; the sun turns
    /// with the time of day in [`DayTime::light`].
    pub(crate) fn spawn_sky(
        mut commands: Commands<'_, '_>,
        mut media: ResMut<'_, Assets<ScatteringMedium>>,
    ) {
        commands.spawn((
            Self::atmosphere(media.add(Self::medium())),
            DespawnOnExit(GameState::InGame),
        ));
        commands.spawn((
            DespawnOnExit(GameState::InGame),
            // Shader options size the shadow cascades when the sun spawns.
            DirectionalLight {
                shadow_maps_enabled: true,
                illuminance: lux::RAW_SUNLIGHT,
                ..default()
            },
        ));
        tracing::info!("environment spawned: sun and atmosphere");
    }

    /// Camera components for the physically based sky.
    #[must_use]
    pub fn bundle() -> impl Bundle {
        (
            Self::default(),
            AtmosphereSettings::default(),
            AtmosphereEnvironmentMapLight::default(),
            // RAW_SUNLIGHT is very bright; raise exposure to match.
            Exposure {
                ev100: EyeAdaptation::BASE_EV,
            },
            Tonemapping::AcesFitted,
        )
    }
}
