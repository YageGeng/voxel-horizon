//! Sun, atmosphere and fog.

use bevy::camera::Exposure;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::light_consts::lux;
use bevy::light::{
    Atmosphere, AtmosphereEnvironmentMapLight, CascadeShadowConfigBuilder,
};
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;

/// Components a world camera needs for sky, exposure and distance fog.
pub struct CameraEnvironment;

impl CameraEnvironment {
    /// Spawns the sun and the planet atmosphere.
    pub(crate) fn spawn_sky(
        mut commands: Commands<'_, '_>,
        mut media: ResMut<'_, Assets<ScatteringMedium>>,
    ) {
        commands.spawn(Atmosphere::earth(
            media.add(ScatteringMedium::earth(256, 256)),
        ));
        commands.spawn((
            DirectionalLight {
                shadow_maps_enabled: true,
                illuminance: lux::RAW_SUNLIGHT,
                ..default()
            },
            CascadeShadowConfigBuilder {
                maximum_distance: 160.0,
                ..default()
            }
            .build(),
            Transform::from_xyz(0.4, 1.0, 0.3).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        tracing::info!("environment spawned: sun and atmosphere");
    }

    /// Camera components for the physically based sky.
    ///
    /// ponytail: no `DistanceFog`; the atmosphere's aerial perspective
    /// hazes distant terrain. Add a fog tuned to the exposure if chunk
    /// edges at the view distance become distracting.
    #[must_use]
    pub fn bundle() -> impl Bundle {
        (
            AtmosphereSettings::default(),
            AtmosphereEnvironmentMapLight::default(),
            // RAW_SUNLIGHT is very bright; raise exposure to match.
            Exposure { ev100: 13.0 },
            Tonemapping::AcesFitted,
        )
    }
}
