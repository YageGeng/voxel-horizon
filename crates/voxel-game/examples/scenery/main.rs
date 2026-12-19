//! Flies the spectator camera to fixed viewpoints of the reference seed and saves a
//! screenshot at each, so look changes (biome colors, fog, lighting, water) can be compared
//! from the same poses. A water source poured on a meadow slope east of spawn shows flowing
//! water.
//!
//! `cargo run -p voxel-game --release --example scenery -- <out-dir> [preset] [ticks]`, where
//! the preset is one of `low`, `medium`, `high`, `ultra` and `classic`.
//!
//! Without a preset the adapter picks one, as in the game; `classic` renders with shaders off.
//! Each view logs the median frame time of its last 120 frames before its screenshot.

use std::path::PathBuf;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use voxel_avatar::HidePlayerAvatar;
use voxel_block::BlockId;
use voxel_core::{DayTime, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::{PlayerSet, SpectatorCamera};
use voxel_render::{ShaderOptions, ShaderProfile};
use voxel_world::{Generator, ReadVoxels, StreamingStats, VoxelWorld};

/// Output directory for screenshots.
#[derive(Resource)]
struct OutDir(PathBuf);

/// What the capture reads: loading progress, the terrain, the world to pour water into,
/// where screenshots go, the frame times of the view on screen and the pour state.
#[derive(SystemParam)]
struct Capture<'w, 's> {
    time: Res<'w, Time<Real>>,
    /// Frame times of the current view's last frames, in milliseconds.
    frame_times: Local<'s, Vec<f64>>,
    /// Whether the stream source has been poured or given up on.
    poured: Local<'s, bool>,
    stats: Option<Res<'w, StreamingStats>>,
    terrain: Option<Res<'w, Generator>>,
    /// Absent until the content has loaded.
    world: Option<VoxelWorld<'w, 's>>,
    out: Res<'w, OutDir>,
}

// Every view and the stream source were surveyed on terrain revision 14.
const _: () = assert!(
    voxel_world::TERRAIN_REVISION == 14,
    "re-survey the scenery views for the new terrain"
);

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
    /// Last frames of each view whose median frame time is logged.
    const TIMED: u32 = 120;
    /// Column at the top of a meadow slope east of spawn that steps down five blocks over
    /// the next eight toward -x; a source poured on it runs downhill while the first view
    /// holds.
    const STREAM_SOURCE: IVec2 = IVec2::new(348, 40);
    /// Column over a sealed stone chamber dug under the plains north of spawn, lit only by a
    /// torch: where exposure adapts to the dark and the torch's flame blooms.
    const CAVE: IVec2 = IVec2::new(24, -48);
    /// Depth of the chamber's floor below the surface.
    const CAVE_DEPTH: i32 = 14;
    /// Height of the chamber, in blocks.
    const CAVE_HEIGHT: i32 = 4;
    const VIEWS: [Self; 13] = [
        // Down the slope west of the source, looking east up the steps at the water poured on
        // its top as it runs toward the eye in sloped, flowing surfaces.
        Self {
            name: "stream",
            focus: Vec3::new(344., 0., 40.),
            offset: Vec3::new(-9., 8., -1.),
        },
        // Over the plains, looking across the savanna belt that separates them from the
        // desert's edge.
        Self {
            name: "plains-desert",
            focus: Vec3::new(-16., 0., -262.),
            offset: Vec3::new(-40., 30., 80.),
        },
        // Over the snowy plateau's edge, looking down across the alpine and tundra fringe
        // to the taiga below it.
        Self {
            name: "forest-snowy",
            focus: Vec3::new(1088., 0., -650.),
            offset: Vec3::new(40., 28., 24.),
        },
        // High over the spawn plains, looking southwest across the river and the forest belt.
        Self {
            name: "overview",
            focus: Vec3::new(-60., 0., 40.),
            offset: Vec3::new(140., 120., 140.),
        },
        // Fourteen blocks over the plains just east of the spawn river, looking west past
        // the edge of the loaded terrain, where distance fog meets the sky.
        Self {
            name: "horizon",
            focus: Vec3::new(-240., 0., -60.),
            offset: Vec3::new(240., 14., 0.),
        },
        // Two blocks over open ground, looking up at the edge of the forest belt east of
        // spawn toward the sun, where crowns are lit from behind.
        Self {
            name: "canopy",
            focus: Vec3::new(83., 8., -64.),
            offset: Vec3::new(-13., -7., -10.),
        },
        // A few blocks over open meadow, looking north at a birch beside the chestnuts of
        // the forest belt.
        Self {
            name: "birch",
            focus: Vec3::new(136., 5., -82.),
            offset: Vec3::new(-4., -2., -16.),
        },
        // At eye height in the shadow a lone birch casts west, looking east up its trunk
        // toward the sun through the underside of its crown.
        Self {
            name: "shade",
            focus: Vec3::new(16., 8.6, -40.),
            offset: Vec3::new(-12.5, -7., -2.5),
        },
        // Six blocks over the head of a shallow bay, looking south at a grazing angle down
        // the inlet, which deepens from three blocks near the eye to over twenty toward the
        // open sea.
        Self {
            name: "sea",
            focus: Vec3::new(-280., 7., -1186.),
            offset: Vec3::new(-20., 6., 96.),
        },
        // High over the eastern coast, looking down sixty degrees toward the sun, so still water would mirror it at the center, across a shelf that falls from
        // four blocks deep near the shore to sixteen.
        Self {
            name: "shallows",
            focus: Vec3::new(1675., 10., 800.),
            offset: Vec3::new(-20., 35., 0.),
        },
        // Seven blocks under the sea, looking west up the rising shelf toward the shore,
        // with the surface overhead.
        Self {
            name: "underwater",
            focus: Vec3::new(1682., 3., 808.),
            offset: Vec3::new(28., 0., -8.),
        },
        // Over a snowy river pool five blocks deep at the center, looking down away from the
        // sun at a bed among the snowy biome's banks. No lake lies in a snowy biome near
        // spawn, so the view frames the deepest reach of a river instead.
        Self {
            name: "snowy-lake",
            focus: Vec3::new(1318., 5., 1560.),
            offset: Vec3::new(14., 26., 14.),
        },
        // Inside the sealed chamber under the cave column, looking down across it at the torch on its
        // floor after the eye has had the view's hold to adapt to the dark. The focus stays
        // on the chamber's column, whose surface the chamber's depth is measured from.
        Self {
            name: "cave",
            focus: Vec3::new(24.5, -13.5, -48.5),
            offset: Vec3::new(-2.5, 1.8, 2.3),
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

    /// Hollows a 7×7 chamber [`Self::CAVE_DEPTH`] blocks under [`Self::CAVE`] and stands a
    /// torch on its floor one block -z of the center, under the cave view's focus; the rock
    /// around seals it from the sky.
    fn dig_cave(world: &mut VoxelWorld<'_, '_>, terrain: &Generator) {
        let ground = terrain.0.surface_height(Self::CAVE.x, Self::CAVE.y);
        let floor = ground - Self::CAVE_DEPTH;
        let registry = world.registry();
        let Some(torch) = registry
            .block_by_name("torch")
            .map(|block| registry.default_state(block))
        else {
            tracing::warn!("there is no torch to light the cave");
            return;
        };
        for x in -3..=3 {
            for z in -3..=3 {
                for y in 0..Self::CAVE_HEIGHT {
                    let cell = IVec3::new(
                        Self::CAVE.x + x,
                        floor + y,
                        Self::CAVE.y + z,
                    );
                    if let Err(error) = world.set_block(cell, BlockId::AIR) {
                        tracing::warn!(
                            "could not dig the cave at {cell}: {error}"
                        );
                        return;
                    }
                }
            }
        }
        // The cell whose center the cave view aims at, since the view takes its ground
        // height from the column the focus truncates to.
        let center = IVec3::new(Self::CAVE.x, floor, Self::CAVE.y - 1);
        match world.set_block(center, torch) {
            Ok(_) => tracing::info!("lit a cave at {center}"),
            Err(error) => tracing::warn!("could not light the cave: {error}"),
        }
    }

    /// Pours a water source on [`Self::STREAM_SOURCE`]. Fails while its column has not
    /// streamed in.
    fn pour_stream(
        world: &mut VoxelWorld<'_, '_>,
        terrain: &Generator,
    ) -> Result<IVec3, String> {
        let source = Self::STREAM_SOURCE;
        let ground = terrain.0.surface_height(source.x, source.y);
        let cell = IVec3::new(source.x, ground + 1, source.y);
        let registry = world.registry();
        let water = registry
            .block_by_name("water")
            .map(|block| registry.default_state(block))
            .ok_or("there is no water to pour")?;
        world
            .set_block(cell, water)
            .map(|_| cell)
            .map_err(|error| format!("at {cell}: {error}"))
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
                if let Some(world) = capture.world.as_mut() {
                    Self::dig_cave(world, &terrain);
                }
            },
            2 => keys.release(KeyCode::F4),
            _ => {},
        }
        // The source may lie beyond a short view distance, so keep trying until the
        // stream view has streamed its column in, and give up when that view ends.
        if !*capture.poured
            && let Some(world) = capture.world.as_mut()
        {
            match Self::pour_stream(world, &terrain) {
                Ok(cell) => {
                    tracing::info!("poured water at {cell}");
                    *capture.poured = true;
                },
                Err(error) if *frames == 10 + Self::HOLD => {
                    tracing::warn!("could not pour the stream: {error}");
                    *capture.poured = true;
                },
                Err(_) => {},
            }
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
        // The view's last frames, once streaming and exposure have settled.
        if local % Self::HOLD >= Self::HOLD - Self::TIMED {
            capture
                .frame_times
                .push(capture.time.delta().as_secs_f64() * 1000.);
        }
        if local % Self::HOLD == Self::HOLD - 1 {
            let times = &mut capture.frame_times;
            times.sort_unstable_by(f64::total_cmp);
            if let Some(median) = times.get(times.len() / 2) {
                tracing::info!(
                    "{}: median frame {:.2} ms over {} frames",
                    view.name,
                    median,
                    times.len()
                );
            }
            times.clear();
            let path = capture.out.0.join(format!("{}.png", view.name));
            tracing::info!("saving {}", path.display());
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
        }
    }
}

/// Runs the game on the reference seed without the player's avatar in view: `scenery
/// [out] [low|medium|high|ultra|classic] [ticks]`, the clock stopped at `ticks`, by default
/// [`DayTime::TUNED`], when the sun stands where the views were tuned.
fn main() -> AppExit {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let mut app = App::new();
    if let Some(name) = args.next() {
        // A mistyped preset must not fall back to the adapter's pick and mislabel the shots.
        match name.parse::<ShaderProfile>() {
            Ok(profile) => {
                app.insert_resource(profile.options());
            },
            Err(_) if name == "classic" => {
                app.insert_resource(ShaderOptions::classic());
            },
            Err(error) => {
                eprintln!("{error}");
                return AppExit::error();
            },
        }
    }
    let ticks = match args.next().map(|ticks| ticks.parse()) {
        None => DayTime::TUNED,
        Some(Ok(ticks)) => ticks,
        Some(Err(error)) => {
            eprintln!("the time of day must be a tick count: {error}");
            return AppExit::error();
        },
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
