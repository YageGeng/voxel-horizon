//! Photograph the regional landscape without player edits or UI.
//! Run with cargo run --release -p voxel-game --example landscapes -- <directory> [route.json].
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    window::PrimaryWindow,
};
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

/// Advance only after the current viewpoint has finished streaming and its exposure has settled.
#[derive(Resource)]
struct Album {
    output: PathBuf,
    shots: VecDeque<Shot>,
    settled: u32,
}

impl Album {
    /// Match all frames to a fixed resolution independent of monitor scaling.
    fn setup(mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>) {
        window.resolution.set_physical_resolution(1920, 1080);
    }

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
        if !active {
            keys.press(KeyCode::F4);
            return;
        }
        keys.release(KeyCode::F4);
        time.ticks = shot.ticks;
        weather.set_if_neq(WeatherPreset(shot.weather));
        let [eye, target] = shot.view.map(Vec3::from_array);
        *transform =
            Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }

    /// Allow propagation after moving before testing generation, mesh and readback completion.
    fn capture(
        mut album: ResMut<'_, Self>,
        mut commands: Commands<'_, '_>,
        queues: StreamingQueues<'_, '_>,
        horizon: Res<'_, HorizonCoverage>,
        mut exit: MessageWriter<'_, AppExit>,
        mut ui: Query<'_, '_, &mut Visibility, With<Node>>,
    ) {
        for mut visibility in &mut ui {
            visibility.set_if_neq(Visibility::Hidden);
        }
        if album.shots.is_empty() {
            album.settled += 1;
            if album.settled == 20 {
                exit.write(AppExit::Success);
            }
            return;
        }
        if horizon.pending != 0
            || queues.generation() != (0, 0)
            || queues.mesh() != (0, 0)
        {
            album.settled = 0;
            return;
        }
        album.settled += 1;
        if album.settled < 32 {
            return;
        }
        if let Some(shot) = album.shots.pop_front() {
            let path = album.output.join(format!("{}.png", shot.name));
            tracing::info!(
                "capturing {} at {:?}, sun tick {}, {} chunks",
                path.display(),
                shot.view,
                shot.ticks,
                queues.loaded()
            );
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            album.settled = 0;
        }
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
        .insert_resource(Album {
            output,
            shots,
            settled: 0,
        })
        .add_systems(Startup, Album::setup)
        .add_systems(
            Update,
            Album::aim
                .before(PlayerSet::Input)
                .run_if(in_state(GameState::InGame)),
        )
        .add_systems(
            PostUpdate,
            Album::capture.run_if(in_state(GameState::InGame)),
        )
        .run()
}
