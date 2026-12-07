//! Flies the spectator camera to fixed viewpoints of the reference seed and saves a
//! screenshot at each, so look changes (biome colors, fog, lighting, water) can be compared
//! from the same poses. A water source poured on a slope near spawn shows flowing water.
//!
//! `cargo run -p voxel-game --release --example scenery -- <out-dir> [high|performance]`
//!
//! Without a tier the adapter picks one, as in the game.

use std::path::PathBuf;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use voxel_assets::WorldSeed;
use voxel_game::GamePlugin;
use voxel_player::{HidePlayerAvatar, PlayerSet, SpectatorCamera};
use voxel_render::{DayTime, TerrainQuality};
use voxel_world::{Generator, ReadVoxels, StreamingStats, VoxelWorld};

/// Output directory for screenshots.
#[derive(Resource)]
struct OutDir(PathBuf);

/// What the capture reads: loading progress, the terrain, the world to pour water into
/// and where screenshots go.
#[derive(SystemParam)]
struct Capture<'w, 's> {
    stats: Option<Res<'w, StreamingStats>>,
    terrain: Option<Res<'w, Generator>>,
    /// Absent until the content has loaded.
    world: Option<VoxelWorld<'w, 's>>,
    out: Res<'w, OutDir>,
}

/// A camera pose aimed at one column of the reference seed.
struct View {
    /// Screenshot file stem.
    name: &'static str,
    /// Point the camera looks at: x and z pick the column, y is the height above its surface.
    focus: Vec3,
    /// Camera position relative to that point.
    offset: Vec3,
}

impl View {
    /// Seed whose biome edges the views frame.
    const SEED: i32 = 20_261_128;
    /// Frames spent at each view: streaming the area in, then settling.
    const HOLD: u32 = 360;
    /// Column at the top of a slope near spawn that steps down seven blocks over the next
    /// eight toward +x; a source poured on it runs downhill while the first view holds.
    const STREAM_SOURCE: IVec2 = IVec2::new(-2, 4);
    const VIEWS: [Self; 12] = [
        // Down the slope east of spawn, looking west up the steps at the water poured on its
        // top as it runs toward the eye in sloped, flowing surfaces.
        Self {
            name: "stream",
            focus: Vec3::new(2., 0., 4.),
            offset: Vec3::new(9., 8., 1.),
        },
        Self {
            name: "plains-desert",
            focus: Vec3::new(-17., 0., 103.),
            offset: Vec3::new(-36., 30., -36.),
        },
        Self {
            name: "forest-snowy",
            focus: Vec3::new(-150., 0., 0.),
            offset: Vec3::new(40., 28., 24.),
        },
        Self {
            name: "overview",
            focus: Vec3::new(-60., 0., 40.),
            offset: Vec3::new(140., 120., 140.),
        },
        // Eye level ten blocks over the shore at (0, -60), looking west past the edge of the
        // loaded terrain, where distance fog meets the sky.
        Self {
            name: "horizon",
            focus: Vec3::new(-240., 0., -60.),
            offset: Vec3::new(240., 14., 0.),
        },
        // Two blocks over open ground at (-152, -16), looking up at the forest edge toward the
        // sun, where crowns are lit from behind.
        Self {
            name: "canopy",
            focus: Vec3::new(-139., 8., -6.),
            offset: Vec3::new(-13., -7., -10.),
        },
        // A few blocks over open ground at (-152, -16), looking north into the forest at the
        // birches rooted around (-148, 0) among the other trees.
        Self {
            name: "birch",
            focus: Vec3::new(-148., 5., 0.),
            offset: Vec3::new(-4., -2., -16.),
        },
        // At eye height under a lone tree at (-16, -34), looking out toward the sun through the
        // underside of its crown.
        Self {
            name: "shade",
            focus: Vec3::new(0., 9.6, -22.),
            offset: Vec3::new(-15.5, -2., -11.5),
        },
        // Six blocks over a shallow bay at (-660, -1084), looking south at a grazing angle across
        // the sea, which deepens from three blocks near the eye to over twenty.
        Self {
            name: "sea",
            focus: Vec3::new(-640., 27., -1180.),
            offset: Vec3::new(-20., 6., 96.),
        },
        // High over the bay at (-614, -1131), looking down sixty degrees toward the sun, so still
        // water would mirror it at the center, across a bed that falls from four blocks deep
        // near the shore to sixteen.
        Self {
            name: "shallows",
            focus: Vec3::new(-600., 10., -1120.),
            offset: Vec3::new(-14., 35., -10.5),
        },
        // Seven blocks under the sea at (-608, -1148), looking north up the rising bed toward
        // the shore, with the surface overhead.
        Self {
            name: "underwater",
            focus: Vec3::new(-600., 3., -1120.),
            offset: Vec3::new(-8., 0., -28.),
        },
        // Over the shore of a clear snowy lake at (16, -424), eight blocks deep at the center,
        // looking down away from the sun at a bed tinted the snowy biome's deeper blue.
        Self {
            name: "snowy-lake",
            focus: Vec3::new(16., 8., -424.),
            offset: Vec3::new(14., 26., 14.),
        },
    ];

    /// Spectator transform at this view, looking at the focus point.
    fn transform(&self, terrain: &Generator) -> Transform {
        let ground = terrain
            .0
            .surface_height(self.focus.x as i32, self.focus.z as i32);
        let focus = self.focus + Vec3::Y * ground as f32;
        Transform::from_translation(focus + self.offset)
            .looking_at(focus, Vec3::Y)
    }

    /// Switches to the spectator once the spawn area is loaded, holds each view and
    /// saves its screenshot, then exits.
    fn advance(
        mut commands: Commands<'_, '_>,
        mut capture: Capture<'_, '_>,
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
            1 => {
                keys.press(KeyCode::F4);
                let source = Self::STREAM_SOURCE;
                let ground = terrain.0.surface_height(source.x, source.y);
                let cell = IVec3::new(source.x, ground + 1, source.y);
                let poured = capture.world.as_mut().and_then(|world| {
                    let registry = world.registry();
                    let water = registry
                        .default_state(registry.block_by_name("water")?);
                    Some(world.set_block(cell, water))
                });
                match poured {
                    Some(Ok(_)) => tracing::info!("poured water at {cell}"),
                    Some(Err(error)) => {
                        tracing::warn!(
                            "could not pour water at {cell}: {error}"
                        );
                    }
                    None => tracing::warn!("there is no water to pour"),
                }
            }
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

/// Runs the game on the reference seed without the player's avatar in view: `scenery
/// [out] [high|performance] [ticks]`, the clock stopped at `ticks`, by default
/// [`DayTime::TUNED`], when the sun stands where the views were tuned.
fn main() -> AppExit {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let mut app = App::new();
    match args.next().as_deref() {
        None => {}
        Some("high") => {
            app.insert_resource(TerrainQuality::High);
        }
        Some("performance") => {
            app.insert_resource(TerrainQuality::Performance);
        }
        // A mistyped tier must not fall back to the adapter's pick and mislabel the shots.
        Some(other) => {
            eprintln!(
                "unknown quality tier {other}, expected high or performance"
            );
            return AppExit::error();
        }
    }
    let ticks = match args.next().map(|ticks| ticks.parse()) {
        None => DayTime::TUNED,
        Some(Ok(ticks)) => ticks,
        Some(Err(error)) => {
            eprintln!("the time of day must be a tick count: {error}");
            return AppExit::error();
        }
    };
    app.add_plugins(GamePlugin)
        .insert_resource(WorldSeed(View::SEED))
        .insert_resource(DayTime {
            ticks,
            advance: false,
        })
        .insert_resource(HidePlayerAvatar)
        .insert_resource(OutDir(out))
        // Before input handling, so the F4 press is seen in the frame it is made.
        .add_systems(Update, View::advance.before(PlayerSet::Input))
        .run()
}
