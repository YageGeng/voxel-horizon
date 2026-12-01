//! Runs the game, waits for the initial load and saves screenshots:
//! the player's view, the F3 panel, then the spectator camera looking at the sky.
//!
//! `cargo run -p voxel-game --release --example tour -- <out-dir>`

use std::path::PathBuf;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use voxel_game::GamePlugin;
use voxel_player::SpectatorCamera;
use voxel_world::StreamingStats;

/// Output directory for screenshots.
#[derive(Resource)]
struct OutDir(PathBuf);

/// Runs the tour.
fn main() -> AppExit {
    let out = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    App::new()
        .add_plugins((GamePlugin, FrameTimeDiagnosticsPlugin::default()))
        .insert_resource(OutDir(out))
        .add_systems(Update, tour.before(voxel_player::PlayerSet::Input))
        .run()
}

/// Read-only inputs of the tour.
#[derive(SystemParam)]
struct TourInfo<'w> {
    stats: Option<Res<'w, StreamingStats>>,
    out: Res<'w, OutDir>,
    diagnostics: Res<'w, DiagnosticsStore>,
}

/// Steps through the tour once the initial area is meshed.
fn tour(
    mut commands: Commands<'_, '_>,
    info: TourInfo<'_>,
    mut keys: ResMut<'_, ButtonInput<KeyCode>>,
    mut spectator: Query<'_, '_, &mut Transform, With<SpectatorCamera>>,
    mut frames: Local<'_, u32>,
    mut exit: MessageWriter<'_, AppExit>,
) {
    if !info.stats.as_ref().is_some_and(|s| s.initial_done) {
        return;
    }
    *frames += 1;
    let shot = |commands: &mut Commands<'_, '_>, name: &str| {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(info.out.0.join(name)));
    };
    match *frames {
        60 => shot(&mut commands, "player.png"),
        70 | 82 => keys.press(KeyCode::F3),
        71 | 83 => keys.release(KeyCode::F3),
        80 => shot(&mut commands, "debug-hud.png"),
        90 => keys.press(KeyCode::F4),
        91 => keys.release(KeyCode::F4),
        95 => {
            for mut t in &mut spectator {
                t.translation.y += 40.0;
                t.rotation = Quat::from_euler(EulerRot::YXZ, 0.6, -0.35, 0.0);
            }
        }
        150 => shot(&mut commands, "overview.png"),
        160 => {
            for mut t in &mut spectator {
                t.rotation = Quat::from_euler(EulerRot::YXZ, 0.6, 0.5, 0.0);
            }
        }
        220 => shot(&mut commands, "sky.png"),
        250 => {
            let fps = info
                .diagnostics
                .get(&FrameTimeDiagnosticsPlugin::FPS)
                .and_then(bevy::diagnostic::Diagnostic::smoothed);
            tracing::info!("tour finished, smoothed fps {:?}", fps);
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
