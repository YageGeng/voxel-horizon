//! Sampling budgets for the playable world's cameras and directional shadows.
use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap,
};
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use wgpu_types::DeviceType;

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
    pub fn configure_game(
        mut commands: Commands<'_, '_>,
        adapter: Res<'_, RenderAdapterInfo>,
        requested: Option<Res<'_, Self>>,
        mut shadows: ResMut<'_, DirectionalLightShadowMap>,
    ) {
        let quality = requested
            .as_deref()
            .copied()
            .unwrap_or_else(|| adapter.device_type.into());
        if quality == Self::Performance {
            shadows.size = shadows.size.min(1024);
        }
        tracing::info!(
            "terrain rendering on {} uses {:?} quality, {:?} and {}px shadow maps",
            adapter.name,
            quality,
            quality.msaa(),
            shadows.size
        );
        commands.insert_resource(quality);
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

    /// Exercises the startup system, including explicit overrides and caller-supplied shadow sizes.
    #[test]
    fn adapter_defaults_and_explicit_budgets_reach_the_world() {
        for (device, requested, initial, expected, size) in [
            (
                DeviceType::IntegratedGpu,
                None,
                2048,
                TerrainQuality::Performance,
                1024,
            ),
            (DeviceType::Cpu, None, 512, TerrainQuality::Performance, 512),
            (
                DeviceType::DiscreteGpu,
                None,
                2048,
                TerrainQuality::High,
                2048,
            ),
            (
                DeviceType::IntegratedGpu,
                Some(TerrainQuality::High),
                2048,
                TerrainQuality::High,
                2048,
            ),
        ] {
            let mut world = World::new();
            world.insert_resource(RenderAdapterInfo::new(AdapterInfo::new(
                device,
                Backend::Vulkan,
            )));
            world.insert_resource(DirectionalLightShadowMap { size: initial });
            if let Some(quality) = requested {
                world.insert_resource(quality);
            }
            world
                .run_system_once(TerrainQuality::configure_game)
                .expect("configured terrain");
            let quality = *world.resource::<TerrainQuality>();
            assert_eq!(quality, expected);
            assert_eq!(
                world.resource::<DirectionalLightShadowMap>().size,
                size
            );
            assert_eq!(quality.sun_shadows().bounds.last(), Some(&160.));
            if quality == TerrainQuality::Performance {
                assert!(quality.sun_shadows().bounds.len() <= 2);
                assert_eq!(quality.msaa(), Msaa::Off);
            }
        }
    }
}
