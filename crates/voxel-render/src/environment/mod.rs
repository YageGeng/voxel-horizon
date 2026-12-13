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
use typed_builder::TypedBuilder;
use voxel_state::GameState;

pub use daylight::{Daylight, SkyLight};
pub use daytime::{DayTimeVisuals, SkyFrame};
pub use exposure::EyeAdaptation;
pub(crate) use fog::VoidSkirt;
pub use fog::{BorderFog, FogBuffer, FogSettings, HeightLayer, TerrainFog};
pub(crate) use probe::SkyProbePlugin;
use probe::{InactiveSkyView, SkyProbeLuts};
pub(crate) use sky::SkyDome;

/// Components a world camera needs for sky, exposure and distance fog, and the game state
/// around its eye that shader effects follow, like the variables Iris gives shader packs.
///
/// Water seen from the air reads the depth of the bed behind it from the depth prepass
/// texture, which the water plugin fills once the opaque pass has drawn the terrain.
#[derive(Component, Clone, Copy, ExtractComponent, TypedBuilder)]
#[require(DepthPrepass, EyeAdaptation)]
#[extract_app(RenderApp)]
#[extract_component_sync_target((Self, InactiveSkyView, SkyProbeLuts))]
pub struct CameraEnvironment {
    /// Whether the eye is inside the rendered volume of a water block.
    #[builder(default)]
    pub underwater: bool,
    /// Sky and block light, 0 to 1, of the cell around the eye; open daylight until the
    /// world reports the real light, which leaves exposure at its tuned level.
    #[builder(default = Vec2::new(1.0, 0.0))]
    pub eye_light: Vec2,
    /// How deep in an enclosed cave the eye is, 0 to 1, eased over half a second.
    #[builder(default)]
    pub cave: f32,
    /// World height of the surface of the water around an eye under water; meaningless in
    /// air.
    #[builder(default)]
    pub water_surface: f32,
}

impl Default for CameraEnvironment {
    /// A dry eye in open daylight.
    fn default() -> Self {
        Self::builder().build()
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
    /// with the time of day in [`Daylight::light`].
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

    /// The atmosphere and the light probe it generates, which classic rendering takes off a
    /// camera and gives back.
    #[must_use]
    pub fn sky_bundle() -> impl Bundle {
        (
            AtmosphereSettings::default(),
            AtmosphereEnvironmentMapLight::default(),
        )
    }

    /// Camera components for the physically based sky.
    #[must_use]
    pub fn bundle() -> impl Bundle {
        (
            Self::default(),
            Self::sky_bundle(),
            // RAW_SUNLIGHT is very bright; raise exposure to match.
            Exposure {
                ev100: EyeAdaptation::BASE_EV,
            },
            Tonemapping::AcesFitted,
        )
    }
}
