//! Publish the authoritative window and sample local precipitation from that same grid.
mod precipitation;

use crate::sky::SkyColumns;
use bevy::{ecs::system::SystemParam, prelude::*};
use precipitation::Precipitation;
use typed_builder::TypedBuilder;
use voxel_chunk::Biome;
use voxel_core::{DayTime, GameState, Weather, WeatherKey, WeatherKind};
use voxel_render::{
    CameraEnvironment, ForecastCache, RenderSet, SkyFrame, WeatherFrame,
};
use voxel_world::{
    ChunkMap, Forecast, ForecastStamp, Generator, RemoteWorld,
    WeatherSimulation,
};

/// Reproducible conditions for a local scene. Network clients always use the server forecast.
#[derive(Resource, Clone, Copy, Default, PartialEq)]
pub struct WeatherPreset(pub Option<WeatherKind>);

pub(super) struct WeatherPlugin;

impl Plugin for WeatherPlugin {
    /// Resolve weather before sky lighting and update the precipitation mesh once per frame.
    fn build(&self, app: &mut App) {
        app.init_resource::<WeatherFrame>()
            // A scene without a renderer still needs the observer's forecast cache.
            .init_resource::<ForecastCache>()
            .init_resource::<WeatherPreset>()
            .add_systems(OnExit(GameState::InGame), WeatherObserver::clear)
            .add_systems(
                PostUpdate,
                WeatherObserver::sample
                    .in_set(RenderSet::Weather)
                    .run_if(resource_exists::<SkyFrame>)
                    .run_if(resource_exists::<Generator>)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                PostUpdate,
                Precipitation::update
                    .after(RenderSet::Weather)
                    // Publish the final visible geometry for this frame.
                    // A delayed event could otherwise extract a hidden batch.
                    .before(bevy::asset::AssetEventSystems)
                    .before(bevy::transform::TransformSystems::Propagate)
                    .run_if(resource_exists::<SkyFrame>)
                    .run_if(resource_exists::<DayTime>)
                    .run_if(resource_exists::<Assets<Mesh>>)
                    .run_if(resource_exists::<Assets<StandardMaterial>>)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}

/// The scene retains forecast samples even in headless worlds and across material creation.
#[derive(SystemParam, TypedBuilder)]
struct WeatherObserver<'w, 's> {
    time: Res<'w, SkyFrame>,
    generator: Res<'w, Generator>,
    columns: Res<'w, SkyColumns>,
    map: Res<'w, ChunkMap>,
    #[builder(default)]
    server: Option<Res<'w, Forecast>>,
    #[builder(default)]
    remote: Option<Res<'w, RemoteWorld>>,
    preset: Res<'w, WeatherPreset>,
    simulation: ResMut<'w, WeatherSimulation>,
    stamp: Local<'s, Option<ForecastStamp>>,
    weather: ResMut<'w, ForecastCache>,
    cameras: Query<
        'w,
        's,
        (&'static Camera, &'static voxel_render::CameraPose),
        With<CameraEnvironment>,
    >,
    frame: ResMut<'w, WeatherFrame>,
}

impl WeatherObserver<'_, '_> {
    /// A server correction can replace the same key while paused. Preserve its exact
    /// cells and never synthesize a local forecast while waiting for the first packet.
    fn refresh(&mut self, xz: IVec2, ticks: f64) -> Option<WeatherKind> {
        if self.remote.is_some() {
            *self.stamp = None;
            if let Some(server) = &self.server {
                if server.is_changed() || self.weather.grid().is_none() {
                    self.weather.install(Some(server.grid.clone()));
                }
            } else if self.weather.grid().is_some() {
                self.weather.install(None);
            }
            return None;
        }
        if let Some(preset) = self.preset.0 {
            *self.stamp = None;
            if self.weather.grid().is_some() {
                self.weather.install(None);
            }
            return Some(preset);
        }
        #[expect(
            clippy::cast_sign_loss,
            reason = "The tick is clamped to zero before conversion."
        )]
        let key = WeatherKey::at(xz, ticks.max(0.) as u64);
        if self.generator.is_changed() || self.weather.grid().is_none() {
            *self.stamp = None;
        }
        if let Some(grid) =
            self.simulation
                .window_since(&self.generator, key, &mut self.stamp)
        {
            self.weather.install(Some(Box::new(grid)));
        }
        None
    }

    /// Sample at the camera rather than the body so spectator views follow the landscape.
    fn sample(mut observer: WeatherObserver<'_, '_>) {
        let Some((_, camera)) =
            observer.cameras.iter().find(|(c, _)| c.is_active)
        else {
            // A same-key server correction may arrive during camera hand-over.
            // Force the next active observer to read the latest ordered packet.
            if observer.weather.grid().is_some() {
                observer.weather.install(None);
            }
            return;
        };
        let eye = camera.translation;
        let xz = eye.xz().floor().as_ivec2();
        let ticks = observer.time.ticks();
        // Install a changed window before sampling either lightning or local rain.
        let preset = observer.refresh(xz, ticks);
        let grid = observer.weather.grid();
        let air = preset
            .map(Weather::from)
            .or_else(|| {
                grid.map(|grid| grid.sample(eye.xz().as_dvec2(), ticks))
            })
            .unwrap_or_default();
        let (bolt, flash) = grid
            .and_then(|grid| grid.strongest_strike(eye.xz(), ticks))
            .map_or((None, 0.), |(strike, strength)| (Some(strike), strength));
        let snowy = matches!(
            observer.map.0.biome(xz.x, xz.y),
            Some(Biome::Snowy | Biome::Glacier | Biome::IceCap | Biome::Tundra)
        );
        let exposed = observer
            .columns
            .rain_height(xz)
            .is_some_and(|y| eye.y >= y as f32);
        observer.frame.set_if_neq(
            WeatherFrame::builder()
                .air(air)
                .snowy(snowy)
                .exposed(exposed)
                .drift(WeatherFrame::cloud_drift(air, ticks))
                .flash(flash)
                .bolt(bolt)
                .build(),
        );
    }

    /// Do not leak lightning, a fixed camera override or a wet sky back into the title.
    fn clear(
        mut frame: ResMut<'_, WeatherFrame>,
        mut preset: ResMut<'_, WeatherPreset>,
        mut weather: ResMut<'_, ForecastCache>,
    ) {
        // A new session may start with an identical key but a different seed.
        weather.install(None);
        *frame = WeatherFrame::default();
        *preset = WeatherPreset::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_assets::ContentRules;
    use voxel_core::{WeatherCell, WeatherGrid};

    /// Remote clients wait for their server even with a local preset. A replacement
    /// received during camera hand-over still updates a paused, unchanged eye.
    #[test]
    fn remote_weather_follows_same_key_corrections_and_clears_on_disconnect() {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut world = World::new();
        world.insert_resource(
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .unwrap(),
        );
        world.insert_resource(RemoteWorld);
        world.insert_resource(WeatherPreset(Some(WeatherKind::Storm)));
        world.init_resource::<SkyFrame>();
        world.init_resource::<WeatherFrame>();
        world.init_resource::<ForecastCache>();
        world.init_resource::<WeatherSimulation>();
        world.init_resource::<SkyColumns>();
        world.init_resource::<ChunkMap>();
        let mut schedule = Schedule::default();
        schedule.add_systems(WeatherObserver::sample);
        let eye = world
            .spawn((Camera::default(), CameraEnvironment::default()))
            .id();
        schedule.run(&mut world);
        assert!(world.resource::<ForecastCache>().grid().is_none());
        assert_eq!(world.resource::<WeatherFrame>().air, Weather::default());

        let packet = |issued, sky| {
            let key = WeatherKey::at(IVec2::ZERO, DayTime::START);
            Forecast {
                issued,
                grid: Box::new(WeatherGrid::gather(key, |_| WeatherCell {
                    now: Weather::from(sky).into(),
                    next: Weather::from(sky).into(),
                    strike: None,
                })),
            }
        };
        world.insert_resource(packet(10, WeatherKind::Clear));
        schedule.run(&mut world);
        assert_eq!(
            world.resource::<WeatherFrame>().air.kind(),
            WeatherKind::Clear
        );
        world.get_mut::<Camera>(eye).unwrap().is_active = false;
        world.insert_resource(packet(11, WeatherKind::Rain));
        schedule.run(&mut world);
        world.get_mut::<Camera>(eye).unwrap().is_active = true;
        schedule.run(&mut world);
        assert_eq!(
            world.resource::<WeatherFrame>().air.kind(),
            WeatherKind::Rain
        );
        assert_eq!(
            world.resource::<ForecastCache>().grid(),
            Some(world.resource::<Forecast>().grid.as_ref())
        );
        world.remove_resource::<Forecast>();
        schedule.run(&mut world);
        assert!(world.resource::<ForecastCache>().grid().is_none());
        world.remove_resource::<RemoteWorld>();
        schedule.run(&mut world);
        assert_eq!(
            world.resource::<WeatherFrame>().air.kind(),
            WeatherKind::Storm
        );
        assert!(world.resource::<ForecastCache>().grid().is_none());
    }
}
