//! Air fog over voxel surfaces: the layers `voxel_fog.wesl` draws, the world's fog
//! settings, the cave factor around the eye, and the one buffer all materials share.

mod cave;
mod layers;
mod void;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::storage::ShaderBuffer;

pub use layers::{BorderFog, HeightLayer, TerrainFog};
pub(crate) use void::VoidSkirt;

use super::{CameraEnvironment, DayTimeVisuals, SkyFrame};
use crate::ShaderOptions;

/// What the loaded world tells the fog: where its terrain ends and where its sea lies.
/// Worlds insert it; scenes without it keep the default fog in the buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct FogSettings {
    /// Border fade inside the loaded terrain.
    pub border: BorderFog,
    /// Sea level, if the world has a sea; mist and cave fog measure from it.
    pub sea_level: Option<f32>,
}

/// The one fog buffer every voxel and item material binds, so a new fog rewrites a few
/// bytes instead of every material's bind group. Rewrites of the same size reuse the GPU
/// buffer, so bind groups holding it stay valid.
#[derive(Clone, Debug, ExtractResource, Resource)]
#[extract_app(bevy::render::RenderApp)]
pub struct FogBuffer(pub Handle<ShaderBuffer>);

impl FogBuffer {
    /// A buffer holding the default fog: haze only.
    #[must_use]
    pub fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        let mut buffer = ShaderBuffer::new(
            Vec::<f32>::from(TerrainFog::default()),
            RenderAssetUsages::all(),
        );
        buffer.label = "voxel fog".into();
        Self(buffers.add(buffer))
    }

    /// Makes every voxel and item material draw with `fog`.
    pub fn set(&self, buffers: &mut Assets<ShaderBuffer>, fog: TerrainFog) {
        if let Some(mut buffer) = buffers.get_mut(&self.0) {
            buffer.clear();
            buffer.extend(Vec::<f32>::from(fog));
        }
    }

    /// Writes the fog composed from `inputs` when it differs from the last written.
    pub(crate) fn follow(
        fog: Res<'_, Self>,
        inputs: FogInputs<'_, '_>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
        mut last: Local<'_, Option<TerrainFog>>,
    ) {
        let composed = inputs.compose();
        if *last != Some(composed) {
            fog.set(&mut buffers, composed);
            *last = Some(composed);
        }
    }
}

/// What a frame's fog is composed from: the world's settings, the time of day, the shader
/// options and the world cameras.
#[derive(SystemParam)]
pub(crate) struct FogInputs<'w, 's> {
    settings: Res<'w, FogSettings>,
    // Mist transitions share the phase used to light the fog.
    time: Res<'w, SkyFrame>,
    options: Option<Res<'w, ShaderOptions>>,
    cameras: Query<'w, 's, (&'static Camera, &'static CameraEnvironment)>,
}

impl FogInputs<'_, '_> {
    /// The fog: haze and mist scaled by the density option, mist following the time of day
    /// above the sea, and the active world camera's cave factor.
    fn compose(&self) -> TerrainFog {
        let density = self
            .options
            .as_ref()
            .map_or(1., |o| o.atmosphere.fog_density);
        // Light shafts scatter through the mist too, so a mist the options turn off leaves
        // the buffer as well as the terrain shaders.
        let misty = self
            .options
            .as_ref()
            .is_none_or(|o| o.atmosphere.morning_mist);
        let mist = match self.settings.sea_level {
            Some(sea) if misty => {
                HeightLayer::mist(sea).scaled(density * self.time.mist())
            },
            _ => HeightLayer::NONE,
        };
        // ponytail: one cave factor for all views, from the active world camera; split
        // screens need per-view fog data.
        let eye = self
            .cameras
            .iter()
            .find(|(camera, _)| camera.is_active)
            .map(|(_, environment)| environment);
        let cave = eye.map_or(0., |environment| environment.cave);
        let underwater = eye.is_some_and(|environment| environment.underwater);
        TerrainFog::builder()
            .border(self.settings.border)
            .haze(HeightLayer::HAZE.scaled(density))
            .mist(mist)
            .cave(cave)
            .underwater(if underwater { 1. } else { 0. })
            .build()
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::AssetEvent;

    use super::*;
    use crate::ShaderProfile;

    /// An app that composes fog the way the render plugin does, with a fog buffer and an
    /// active camera whose cave factor is `cave`.
    fn fog_app(
        settings: Option<FogSettings>,
        cave: f32,
    ) -> (App, Handle<ShaderBuffer>) {
        let mut app = App::new();
        app.add_plugins(AssetPlugin::default())
            .init_asset::<ShaderBuffer>()
            .init_resource::<SkyFrame>()
            .add_systems(
                Update,
                FogBuffer::follow.run_if(
                    resource_exists::<FogBuffer>
                        .and_then(resource_exists::<FogSettings>),
                ),
            );
        if let Some(settings) = settings {
            app.insert_resource(settings);
        }
        let fog = FogBuffer::new(
            &mut app.world_mut().resource_mut::<Assets<ShaderBuffer>>(),
        );
        let handle = fog.0.clone();
        app.insert_resource(fog);
        app.world_mut().spawn((
            Camera::default(),
            CameraEnvironment::builder().cave(cave).build(),
        ));
        (app, handle)
    }

    /// The fog the buffer holds.
    fn written(app: &App, handle: &Handle<ShaderBuffer>) -> Vec<f32> {
        app.world()
            .resource::<Assets<ShaderBuffer>>()
            .get(handle)
            .and_then(|b| b.cast_slice::<f32>().map(<[f32]>::to_vec))
            .expect("fog buffer")
    }

    /// Density scales haze and mist, mist follows the time of day above the sea, and the
    /// cave factor and shaft strength pass through; an idle frame writes nothing.
    #[test]
    fn fog_buffer_combines_density_mist_and_cave() {
        let settings = FogSettings {
            sea_level: Some(48.0),
            ..default()
        };
        let (mut app, handle) = fog_app(Some(settings), 0.5);
        // Evaluate the full-density morning layer at civil sunrise.
        app.insert_resource(SkyFrame::from(voxel_core::DayTime {
            ticks: 6 * voxel_core::DayTime::HOUR,
            advance: false,
        }));
        let mut options = ShaderProfile::Low.options();
        options.atmosphere.fog_density = 2.0;
        options.atmosphere.morning_mist = true;
        app.insert_resource(options);
        app.update();
        let expected = TerrainFog::builder()
            .haze(HeightLayer::HAZE.scaled(2.0))
            .mist(HeightLayer {
                density: 0.04,
                floor: 52.0,
                height: 10.0,
            })
            .cave(0.5)
            .build();
        assert_eq!(written(&app, &handle), Vec::<f32>::from(expected));
        let modified = |app: &mut App| {
            app.world_mut()
                .resource_mut::<Messages<AssetEvent<ShaderBuffer>>>()
                .drain()
                .filter(|e| e.is_modified(&handle))
                .count()
        };
        modified(&mut app);
        app.update();
        assert_eq!(modified(&mut app), 0);
    }

    /// The active world camera under water turns on the classic water fog.
    #[test]
    fn fog_follows_the_eye_under_water() {
        let (mut app, handle) = fog_app(Some(FogSettings::default()), 0.);
        app.update();
        assert_eq!(written(&app, &handle).last(), Some(&0.0));
        let world = app.world_mut();
        world
            .query::<&mut CameraEnvironment>()
            .single_mut(world)
            .expect("one camera")
            .underwater = true;
        app.update();
        assert_eq!(written(&app, &handle).last(), Some(&1.0));
    }

    /// A world without a sea level has no mist.
    #[test]
    fn sealess_worlds_have_no_mist() {
        let (mut app, handle) = fog_app(Some(FogSettings::default()), 0.0);
        app.update();
        let fog = written(&app, &handle);
        assert_eq!(fog.get(5), Some(&0.0), "{fog:?}");
    }

    /// Without fog settings, as in standalone scenes, the buffer keeps its default fog.
    #[test]
    fn fog_waits_for_settings() {
        let (mut app, handle) = fog_app(None, 1.0);
        app.update();
        assert_eq!(
            written(&app, &handle),
            Vec::<f32>::from(TerrainFog::default())
        );
        app.world_mut().remove_resource::<FogBuffer>();
        app.update();
    }
}
