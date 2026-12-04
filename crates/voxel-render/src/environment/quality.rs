//! Sampling budgets for the playable world's cameras and directional shadows.
use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap,
};
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use wgpu_types::DeviceType;

use super::CameraEnvironment;

/// The game selects a budget at startup. Standalone scenes retain the high-quality defaults.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerrainQuality {
    /// Single-sample native pixels and two smaller directional shadow maps.
    Performance,
    /// Multisampled geometry and Bevy's full directional shadow budget.
    #[default]
    High,
}

impl From<DeviceType> for TerrainQuality {
    /// Uses the lower bandwidth budget on integrated and software adapters.
    fn from(device: DeviceType) -> Self {
        match device {
            DeviceType::IntegratedGpu | DeviceType::Cpu => Self::Performance,
            _ => Self::High,
        }
    }
}

impl TerrainQuality {
    /// Resolves the game default once, after GPU initialization and before any world view is spawned.
    /// [`TerrainQuality::apply`] then sizes the shadow maps for it.
    pub fn configure_game(
        mut commands: Commands<'_, '_>,
        adapter: Res<'_, RenderAdapterInfo>,
        requested: Option<Res<'_, Self>>,
    ) {
        let quality = requested
            .as_deref()
            .copied()
            .unwrap_or_else(|| adapter.device_type.into());
        tracing::info!(
            "terrain rendering on {} starts at {:?} quality",
            adapter.name,
            quality
        );
        commands.insert_resource(quality);
    }

    /// Moves world cameras, the sun and the shadow atlas to the current tier, including one picked while playing.
    pub(crate) fn apply(
        quality: Res<'_, Self>,
        mut shadows: ResMut<'_, DirectionalLightShadowMap>,
        mut cameras: Query<'_, '_, &mut Msaa, With<CameraEnvironment>>,
        mut suns: Query<
            '_,
            '_,
            &mut CascadeShadowConfig,
            With<DirectionalLight>,
        >,
    ) {
        shadows.size = quality.shadow_map_size();
        for mut msaa in &mut cameras {
            msaa.set_if_neq(quality.msaa());
        }
        for mut cascades in &mut suns {
            *cascades = quality.sun_shadows();
        }
        tracing::info!(
            "terrain rendering now uses {:?} quality, {:?} and {}px shadow maps",
            *quality,
            quality.msaa(),
            shadows.size
        );
    }

    /// Largest directional shadow map side this tier draws.
    const fn shadow_map_size(self) -> usize {
        match self {
            Self::Performance => 1024,
            Self::High => 2048,
        }
    }

    /// Sets scene sampling without changing the window resolution or the pixel-art sampler.
    #[must_use]
    pub fn msaa(self) -> Msaa {
        match self {
            Self::Performance => Msaa::Off,
            Self::High => Msaa::Sample4,
        }
    }

    /// Keeps the sunlight reach in blocks while limiting how many times terrain is drawn.
    pub(super) fn sun_shadows(self) -> CascadeShadowConfig {
        let mut shadows = CascadeShadowConfigBuilder {
            maximum_distance: 160.,
            ..default()
        };
        if self == Self::Performance {
            // WebGL may only support one cascade.
            shadows.num_cascades = shadows.num_cascades.min(2);
        }
        shadows.build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use wgpu_types::{AdapterInfo, Backend};

    /// Exercises the startup system, including explicit overrides.
    #[test]
    fn adapter_defaults_and_explicit_budgets_reach_the_world() {
        for (device, requested, expected) in [
            (DeviceType::IntegratedGpu, None, TerrainQuality::Performance),
            (DeviceType::Cpu, None, TerrainQuality::Performance),
            (DeviceType::DiscreteGpu, None, TerrainQuality::High),
            (
                DeviceType::IntegratedGpu,
                Some(TerrainQuality::High),
                TerrainQuality::High,
            ),
        ] {
            let mut world = World::new();
            world.insert_resource(RenderAdapterInfo::new(AdapterInfo::new(
                device,
                Backend::Vulkan,
            )));
            if let Some(quality) = requested {
                world.insert_resource(quality);
            }
            world
                .run_system_once(TerrainQuality::configure_game)
                .expect("configured terrain");
            let quality = *world.resource::<TerrainQuality>();
            assert_eq!(quality, expected);
            assert_eq!(quality.sun_shadows().bounds.last(), Some(&160.));
            if quality == TerrainQuality::Performance {
                assert!(quality.sun_shadows().bounds.len() <= 2);
                assert_eq!(quality.msaa(), Msaa::Off);
            }
        }
    }

    /// The first tier sizes the shadow atlas, and switching tiers while playing updates live
    /// cameras, the sun and the atlas.
    #[test]
    fn switching_tiers_updates_cameras_sun_and_shadow_maps() {
        let mut app = App::new();
        app.insert_resource(DirectionalLightShadowMap { size: 512 })
            .insert_resource(TerrainQuality::High)
            .add_systems(
                Update,
                TerrainQuality::apply
                    .run_if(resource_exists_and_changed::<TerrainQuality>),
            );
        let camera = app
            .world_mut()
            .spawn((CameraEnvironment::default(), Msaa::Sample4))
            .id();
        let sun = app
            .world_mut()
            .spawn((
                DirectionalLight::default(),
                TerrainQuality::High.sun_shadows(),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().resource::<DirectionalLightShadowMap>().size,
            2048
        );
        *app.world_mut().resource_mut::<TerrainQuality>() =
            TerrainQuality::Performance;
        app.update();
        let world = app.world();
        assert_eq!(world.get::<Msaa>(camera), Some(&Msaa::Off));
        assert_eq!(
            world.get::<CascadeShadowConfig>(sun).unwrap().bounds.len(),
            2
        );
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, 1024);
    }
}
