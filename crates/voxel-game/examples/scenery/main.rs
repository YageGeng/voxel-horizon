//! Flies the spectator camera to fixed viewpoints of the reference seed and saves a
//! screenshot at each, so look changes (biome colors, fog, lighting, water) can be compared
//! from the same poses.
//!
//! `cargo run -p voxel-game --release --example scenery -- <out-dir>`

use std::path::PathBuf;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use voxel_assets::WorldSeed;
use voxel_game::GamePlugin;
use voxel_player::{HidePlayerAvatar, PlayerSet, SpectatorCamera};
use voxel_world::{Generator, StreamingStats};

/// Output directory for screenshots.
#[derive(Resource)]
struct OutDir(PathBuf);

/// What the capture reads: loading progress, the terrain and where screenshots go.
#[derive(SystemParam)]
struct Capture<'w> {
    stats: Option<Res<'w, StreamingStats>>,
    terrain: Option<Res<'w, Generator>>,
    out: Res<'w, OutDir>,
}

/// A camera pose aimed at one column of the reference seed.
struct View {
    /// Screenshot file stem.
    name: &'static str,
    /// Column the camera looks at, on its surface.
    focus: IVec2,
    /// Camera position relative to the focused surface.
    offset: Vec3,
}

impl View {
    /// Seed whose biome edges the views frame.
    const SEED: i32 = 20_261_128;
    /// Frames spent at each view: streaming the area in, then settling.
    const HOLD: u32 = 360;
    const VIEWS: [Self; 4] = [
        Self {
            name: "plains-desert",
            focus: IVec2::new(-17, 103),
            offset: Vec3::new(-36., 30., -36.),
        },
        Self {
            name: "forest-snowy",
            focus: IVec2::new(-150, 0),
            offset: Vec3::new(40., 28., 24.),
        },
        Self {
            name: "overview",
            focus: IVec2::new(-60, 40),
            offset: Vec3::new(140., 120., 140.),
        },
        // Eye level ten blocks over the shore at (0, -60), looking west past the edge of the
        // loaded terrain, where distance fog meets the sky.
        Self {
            name: "horizon",
            focus: IVec2::new(-240, -60),
            offset: Vec3::new(240., 14., 0.),
        },
    ];

    /// Spectator transform at this view, looking at the focused surface.
    fn transform(&self, terrain: &Generator) -> Transform {
        let ground =
            terrain.0.surface_height(self.focus.x, self.focus.y) as f32;
        let focus = Vec3::new(self.focus.x as f32, ground, self.focus.y as f32);
        Transform::from_translation(focus + self.offset)
            .looking_at(focus, Vec3::Y)
    }

    /// Switches to the spectator once the spawn area is loaded, holds each view and
    /// saves its screenshot, then exits.
    fn advance(
        mut commands: Commands<'_, '_>,
        capture: Capture<'_>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut spectator: Query<'_, '_, &mut Transform, With<SpectatorCamera>>,
        mut frames: Local<'_, u32>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let (Some(terrain), true) = (
            capture.terrain,
            capture.stats.is_some_and(|s| s.initial_done),
        ) else {
            return;
        };
        *frames += 1;
        match *frames {
            1 => keys.press(KeyCode::F4),
            2 => keys.release(KeyCode::F4),
            _ => {}
        }
        let Some(local) = frames.checked_sub(10) else {
            return;
        };
        let Some(view) = Self::VIEWS.get((local / Self::HOLD) as usize) else {
            // Leave the last screenshot a few frames to reach the disk.
            if local == Self::VIEWS.len() as u32 * Self::HOLD + 10 {
                tracing::info!("scenery finished");
                exit.write(AppExit::Success);
            }
            return;
        };
        for mut transform in &mut spectator {
            *transform = view.transform(&terrain);
        }
        if local % Self::HOLD == Self::HOLD - 1 {
            let path = capture.out.0.join(format!("{}.png", view.name));
            tracing::info!("saving {}", path.display());
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
        }
    }
}

/// Runs the game on the reference seed without the player's avatar in view.
fn main() -> AppExit {
    let out = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    App::new()
        .add_plugins(GamePlugin)
        .insert_resource(WorldSeed(View::SEED))
        .insert_resource(HidePlayerAvatar)
        .insert_resource(OutDir(out))
        // Before input handling, so the F4 press is seen in the frame it is made.
        .add_systems(Update, View::advance.before(PlayerSet::Input))
        .run()
}
