//! Photograph the regional landscape without player edits or UI.
//! Run with cargo run --release -p voxel-game --example landscapes -- <directory> [route.json].
//! Optional `storm_at: [x, z]` places one storm cell in otherwise clear weather.
#[path = "../common/photo.rs"]
mod photo;

use bevy::prelude::*;
use photo::{PhotoScene, Photographer};
use std::{collections::VecDeque, path::PathBuf};
use voxel_core::{DayTime, WeatherKey, WeatherKind};
use voxel_player::SpectatorCamera;
use voxel_scene::WeatherPreset;
use voxel_world::{
    StreamingAnchor, StreamingConfig, WeatherSimulation, WeatherZone,
};

/// Each entry describes a fixed camera position, target, and sun time for the reference seed.
#[derive(serde::Deserialize, typed_builder::TypedBuilder)]
struct Shot {
    #[builder(default)]
    weather: Option<WeatherKind>,
    /// World blocks, so the same storm can be photographed from either side of a cell boundary.
    #[builder(default)]
    storm_at: Option<[i32; 2]>,
    name: String,
    ticks: u64,
    view: [[f32; 3]; 2],
}

/// The shots still to take, in route order.
#[derive(Resource)]
struct Album {
    shots: VecDeque<Shot>,
}

impl Album {
    /// Switch once to the game's normal streaming spectator, then aim after controller input.
    fn aim(
        album: Res<'_, Self>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut time: ResMut<'_, DayTime>,
        mut weather: ResMut<'_, WeatherPreset>,
        mut simulation: ResMut<'_, WeatherSimulation>,
        mut camera: Query<
            '_,
            '_,
            (&mut Transform, Has<StreamingAnchor>),
            With<SpectatorCamera>,
        >,
    ) {
        let Some(shot) = album.shots.front() else {
            return;
        };
        // Install real forecast zones once per shot, including the first frame before
        // spectator hand-over. A later natural view must not inherit a staged storm.
        if album.is_changed() {
            time.ticks = shot.ticks;
            *simulation = WeatherSimulation::default();
            if let Some(center) = shot.storm_at {
                for (kind, radius_cells) in
                    [(WeatherKind::Clear, u16::MAX), (WeatherKind::Storm, 0)]
                {
                    simulation.add_zone(
                        &time,
                        2 * WeatherKey::INTERVAL,
                        WeatherZone {
                            center: IVec2::from_array(center),
                            radius_cells,
                            conditions: kind.into(),
                        },
                    );
                }
            }
            weather.set_if_neq(WeatherPreset(shot.weather));
        }
        let Ok((mut transform, active)) = camera.single_mut() else {
            return;
        };
        if !Photographer::spectate(&mut keys, active) {
            return;
        }
        let [eye, target] = shot.view.map(Vec3::from_array);
        *transform =
            Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }

    /// Takes the next shot once its view has finished streaming and its exposure has settled.
    fn capture(
        mut album: ResMut<'_, Self>,
        mut photographer: ResMut<'_, Photographer>,
        mut commands: Commands<'_, '_>,
        scene: PhotoScene<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(shot) = album.shots.front() else {
            photographer.finish(&mut exit);
            return;
        };
        // The itinerary moves between distant watersheds, so wait around the current eye.
        if !photographer.settled(&scene) {
            return;
        }
        tracing::info!(
            "photographing {} at {:?}, sun tick {}, {} chunks",
            shot.name,
            shot.view,
            shot.ticks,
            scene.queues.loaded()
        );
        photographer.shoot(&mut commands, &shot.name);
        album.shots.pop_front();
    }
}

/// Render a reproducible tour using the real game plugins and a transient world.
fn main() -> AppExit {
    let mut args = std::env::args_os().skip(1);
    let output = args
        .next()
        .map_or_else(|| PathBuf::from("target/landscapes"), PathBuf::from);
    let route = args.next().map_or_else(
        || include_str!("route.json").to_owned(),
        |path| std::fs::read_to_string(path).expect("read landscape route"),
    );
    let shots: VecDeque<Shot> =
        serde_json::from_str(&route).expect("valid landscape route");
    if shots.iter().any(|shot| {
        // A uniform preset would bypass the staged forecast entirely.
        (shot.weather.is_some() && shot.storm_at.is_some())
            || shot.name.is_empty()
            || !shot
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        tracing::error!(
            "invalid landscape file stem or conflicting weather settings"
        );
        return AppExit::error();
    }
    Photographer::run(output, Album::aim, Album::capture, |app| {
        app.insert_resource(Album { shots });
        // A landscape needs more distant terrain than the elevated photo stages.
        let mut streaming = app.world_mut().resource_mut::<StreamingConfig>();
        streaming.radius = 10;
        streaming.max_in_flight = 348;
    })
}
