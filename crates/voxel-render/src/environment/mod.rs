//! Sun, atmosphere, the night sky, the time of day and fog.

mod daytime;
mod fog;
mod probe;
mod quality;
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

pub use daytime::DayTime;
pub use fog::TerrainFog;
pub(crate) use probe::SkyProbePlugin;
use probe::{InactiveSkyView, SkyProbeLuts};
pub use quality::TerrainQuality;
pub(crate) use sky::SkyDome;

/// Components a world camera needs for sky, exposure and distance fog.
///
/// Water seen from the air reads the depth of the bed behind it from the depth prepass
/// texture, which the water plugin fills once the opaque pass has drawn the terrain.
#[derive(Component, Clone, Copy, Default, ExtractComponent)]
#[require(DepthPrepass)]
#[extract_app(RenderApp)]
#[extract_component_sync_target((Self, InactiveSkyView, SkyProbeLuts))]
pub struct CameraEnvironment {
    /// Whether the eye is inside the rendered volume of a water block.
    pub underwater: bool,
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
        quality: Option<Res<'_, TerrainQuality>>,
    ) {
        commands.spawn((
            Self::atmosphere(media.add(Self::medium())),
            DespawnOnExit(GameState::InGame),
        ));
        commands.spawn((
            DespawnOnExit(GameState::InGame),
            DirectionalLight {
                shadow_maps_enabled: true,
                illuminance: lux::RAW_SUNLIGHT,
                ..default()
            },
            quality
                .as_deref()
                .copied()
                .unwrap_or_default()
                .sun_shadows(),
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
            Exposure { ev100: 13.0 },
            Tonemapping::AcesFitted,
        )
    }
}
