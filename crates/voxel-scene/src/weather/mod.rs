//! Sample a small authoritative weather window at the active world camera.
mod precipitation;

use crate::sky::SkyColumns;
use bevy::{ecs::system::SystemParam, prelude::*};
use precipitation::Precipitation;
use typed_builder::TypedBuilder;
use voxel_chunk::Biome;
use voxel_core::{
    DayTime, GameState, Weather, WeatherGrid, WeatherKey, WeatherKind,
};
use voxel_render::{CameraEnvironment, RenderSet, SkyFrame, WeatherFrame};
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

/// A separate local cache avoids resampling the same 25 cells at frame rate.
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
    local: Local<'s, Option<WeatherGrid>>,
    cameras: Query<
        'w,
        's,
        (&'static Camera, &'static voxel_render::CameraPose),
        With<CameraEnvironment>,
    >,
    frame: ResMut<'w, WeatherFrame>,
}

impl WeatherObserver<'_, '_> {
    /// Sample at the camera rather than the body so spectator views follow the landscape.
    fn sample(mut observer: WeatherObserver<'_, '_>) {
        let Some((_, camera)) =
            observer.cameras.iter().find(|(c, _)| c.is_active)
        else {
            return;
        };
        let eye = camera.translation;
        let xz = eye.xz().floor().as_ivec2();
        let ticks = observer.time.ticks();
        let mut bolt = None;
        let mut flash = 0.;
        let air = if observer.remote.is_none()
            && let Some(preset) = observer.preset.0
        {
            Weather::from(preset)
        } else {
            let grid = if observer.remote.is_some() {
                observer.server.as_ref().map(|s| s.grid.as_ref())
            } else {
                #[expect(
                    clippy::cast_sign_loss,
                    reason = "The tick is clamped to zero before conversion."
                )]
                let key = WeatherKey::at(xz, ticks.max(0.) as u64);
                if observer.generator.is_changed() {
                    *observer.stamp = None;
                }
                if let Some(grid) = observer.simulation.window_since(
                    &observer.generator,
                    key,
                    &mut observer.stamp,
                ) {
                    *observer.local = Some(grid);
                }
                observer.local.as_ref()
            };
            if let Some(grid) = grid {
                for strike in grid.strikes() {
                    let age = ((ticks - strike.tick as f64)
                        / f64::from(DayTime::TPS))
                        as f32;
                    if !(0.0..0.75).contains(&age) {
                        continue;
                    }
                    let distance = (IVec2::from_array(strike.point).as_vec2()
                        - eye.xz())
                    .length();
                    // A short return stroke follows the initial discharge.
                    let strength = ((-age * 11.).exp()
                        + 0.62 * (-(age - 0.145).abs() * 44.).exp())
                        / (1. + (distance / 380.).powi(2));
                    if strength > flash {
                        flash = strength;
                        bolt = Some(strike);
                    }
                }
                grid.sample(eye.xz().as_dvec2(), ticks)
            } else {
                // Before the first ordered forecast there is no local substitute.
                Weather::default()
            }
        };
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
    ) {
        *frame = WeatherFrame::default();
        *preset = WeatherPreset::default();
    }
}
