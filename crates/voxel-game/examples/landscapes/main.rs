//! Photograph the regional landscape without player edits or UI.
//! Run with cargo run --release -p voxel-game --example landscapes -- <directory> [route.json].
#[path = "../common/photo.rs"]
mod photo;

use bevy::prelude::*;
use photo::Photographer;
use std::{collections::VecDeque, path::PathBuf};
use voxel_avatar::HidePlayerAvatar;
use voxel_core::{DayTime, GameState, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::{PlayerSet, SpectatorCamera};
use voxel_render::ShaderProfile;
use voxel_scene::{HorizonCoverage, StreamingQueues, WeatherPreset};
use voxel_world::{StreamingAnchor, StreamingConfig};

/// Each entry describes a fixed camera position, target, and sun time for the reference seed.
#[derive(serde::Deserialize, typed_builder::TypedBuilder)]
struct Shot {
    #[builder(default)]
    weather: Option<voxel_core::WeatherKind>,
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
        let Ok((mut transform, active)) = camera.single_mut() else {
            return;
        };
        if !Photographer::spectate(&mut keys, active) {
            return;
        }
        time.ticks = shot.ticks;
        weather.set_if_neq(WeatherPreset(shot.weather));
        let [eye, target] = shot.view.map(Vec3::from_array);
        *transform =
            Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }

    /// Takes the next shot once its view has finished streaming and its exposure has settled.
    fn capture(
        mut album: ResMut<'_, Self>,
        mut photographer: ResMut<'_, Photographer>,
        mut commands: Commands<'_, '_>,
        queues: StreamingQueues<'_, '_>,
        horizon: Res<'_, HorizonCoverage>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(shot) = album.shots.front() else {
            photographer.finish(&mut exit);
            return;
        };
        if !photographer.settled(&queues, &horizon) {
            return;
        }
        tracing::info!(
            "photographing {} at {:?}, sun tick {}, {} chunks",
            shot.name,
            shot.view,
            shot.ticks,
            queues.loaded()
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
        shot.name.is_empty()
            || !shot
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        tracing::error!("invalid landscape file stem");
        return AppExit::error();
    }
    std::fs::create_dir_all(&output).expect("create screenshot directory");
    App::new()
        .add_plugins(GamePlugin)
        .insert_resource(ShaderProfile::High.options())
        .insert_resource(
            StreamingConfig::builder()
                .radius(10)
                .max_in_flight(348)
                .mesh_swaps_per_frame(96)
                .build(),
        )
        .insert_resource(WorldSeed(20_261_128))
        .insert_resource(DayTime {
            ticks: DayTime::TUNED,
            advance: false,
        })
        .insert_resource(HidePlayerAvatar)
        .insert_resource(Album { shots })
        .insert_resource(Photographer::new(output))
        .add_systems(Startup, Photographer::setup)
        .add_systems(
            Update,
            Album::aim
                .before(PlayerSet::Input)
                .run_if(in_state(GameState::InGame)),
        )
        .add_systems(
            PostUpdate,
            (Photographer::hide_ui, Album::capture)
                .run_if(in_state(GameState::InGame)),
        )
        .run()
}
