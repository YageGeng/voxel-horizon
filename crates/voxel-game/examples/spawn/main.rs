//! Measures the real game window at spawn. Run `cargo run -p voxel-game --example spawn`.
//! Pass `high` or `performance` to compare both budgets at the same desktop scale.
//! Pass `small` for a 960×540 logical window at the existing display scale.
//! Use `order` for identical direct draws in asset or distance order and `ranges` for the same indexed mesh with or without face culling.
//! Use `native` for the unmodified Bevy backend. Run `faces-off` and `faces-on` in separate processes to compare steady spawn frame rates.
//! Pass `faces` to exercise live mesh replacement and verify images, or `compare` for section culling.
mod comparison;

use std::time::Duration;

use bevy::{prelude::*, window::PrimaryWindow};
use voxel_game::GamePlugin;
use voxel_player::Look;
use voxel_render::TerrainQuality;
use voxel_world::{FaceCulling, StreamingStats, TerrainOrder};

/// Runs the normal game with an optional quality override and a bounded frame sample.
fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins(GamePlugin);
    let mut compare = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "compare" => compare = Some(comparison::Comparison::Sections),
            "order" => compare = Some(comparison::Comparison::Order),
            "native" => {
                compare = Some(comparison::Comparison::Spawn(
                    FaceCulling::Disabled,
                    TerrainOrder::Native,
                ))
            }
            "ranges" => compare = Some(comparison::Comparison::Ranges),
            "faces" => compare = Some(comparison::Comparison::Faces),
            "faces-off" => {
                compare = Some(comparison::Comparison::Spawn(
                    FaceCulling::Disabled,
                    TerrainOrder::Near,
                ))
            }
            "faces-on" => {
                compare = Some(comparison::Comparison::Spawn(
                    FaceCulling::Enabled,
                    TerrainOrder::Near,
                ))
            }
            "small" => {
                app.add_systems(Startup, SpawnFrames::small_window);
            }
            "high" => {
                app.insert_resource(TerrainQuality::High);
            }
            "performance" => {
                app.insert_resource(TerrainQuality::Performance);
            }
            _ => {
                eprintln!(
                    "Usage: spawn [compare|order|native|ranges|faces|faces-off|faces-on] [high|performance] [small]"
                );
                return AppExit::error();
            }
        }
    }
    if let Some(comparison) = compare {
        app.add_plugins(comparison);
    } else {
        app.add_systems(Last, SpawnFrames::sample);
    }
    app.add_systems(Update, SpawnFrames::face_canopy).run()
}

/// Inter-frame wall times after the initial area and rendering pipelines have settled.
#[derive(Default)]
struct SpawnFrames {
    warmup: usize,
    frames: Vec<Duration>,
}

impl SpawnFrames {
    /// Reproduces a small desktop window while preserving the user's native scale.
    fn small_window(
        mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>,
    ) {
        window.resolution.set(960., 540.);
    }

    /// Face the wooded hillside at the shipped spawn instead of the adjacent dirt wall.
    fn face_canopy(mut players: Query<'_, '_, &mut Look, Added<Look>>) {
        for mut look in &mut players {
            look.yaw = std::f32::consts::PI;
        }
    }

    /// Reports throughput and tail latency for the same 180 consecutive frames.
    fn sample(
        mut samples: Local<'_, Self>,
        stats: Option<Res<'_, StreamingStats>>,
        time: Res<'_, Time<Real>>,
        window: Single<'_, '_, &Window, With<PrimaryWindow>>,
        quality: Res<'_, TerrainQuality>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if time.elapsed() > Duration::from_secs(120) {
            tracing::error!(
                "spawn benchmark timed out before collecting a full sample"
            );
            exit.write(AppExit::error());
            return;
        }
        if !stats.is_some_and(|s| s.initial_done) {
            return;
        }
        if samples.warmup < 60 {
            samples.warmup += 1;
            return;
        }
        let frames = &mut samples.frames;
        frames.push(time.delta());
        if let Ok(frames) =
            <&mut [Duration; 180]>::try_from(frames.as_mut_slice())
        {
            let elapsed: Duration = frames.iter().sum();
            frames.sort_unstable();
            let ms = |frame: Duration| frame.as_secs_f64() * 1000.;
            println!(
                "{:?} at {}x{} (scale {}), {} frames: {:.1} FPS, median {:.2} ms, P95 {:.2} ms",
                *quality,
                window.physical_width(),
                window.physical_height(),
                window.scale_factor(),
                frames.len(),
                frames.len() as f64 / elapsed.as_secs_f64(),
                ms(frames[89]),
                ms(frames[170]),
            );
            exit.write(AppExit::Success);
        }
    }
}
