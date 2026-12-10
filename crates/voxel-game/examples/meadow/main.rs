//! Measures stationary spawn and a fixed ground-level plains-to-river route in the real game.
//! Run `cargo run --release -p voxel-game --example meadow -- <directory>` for raw frame times.
//! Repeat with `--shots` for screenshots at matching poses without perturbing timing runs.
mod habitat;
mod route;

use route::Route;
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    window::{PresentMode, PrimaryWindow},
    winit::WinitSettings,
};
use voxel_assets::{GameState, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::PlayerSet;
use voxel_render::ShaderProfile;

/// Records raw wall-clock frame intervals or an independently acknowledged capture sequence.
#[derive(Resource)]
struct Output {
    directory: PathBuf,
    samples: Vec<(&'static str, f64)>,
    saves_left: Option<usize>,
}

impl Output {
    /// Writes a screenshot with opaque PNG pixels even on HDR-capable swap chains.
    fn png(image: Image, path: &Path) -> io::Result<()> {
        let pixels = image
            .try_into_dynamic()
            .map_err(io::Error::other)?
            .into_rgb8();
        pixels.save(path).map_err(io::Error::other)
    }

    /// Records completed frame intervals; the first interval follows the first measured pose.
    fn collect(
        mut out: ResMut<'_, Self>,
        route: Res<'_, Route>,
        time: Res<'_, Time<Real>>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if time.elapsed_secs() > 240. {
            tracing::error!(
                "Meadow benchmark timed out at frame {}",
                route.frame
            );
            exit.write(AppExit::error());
            return;
        }
        let frame = route.frame;
        if out.saves_left.is_some() {
            if let Some(name) = Route::snapshot(frame) {
                let path = out.directory.join(format!("{name}.png"));
                commands.spawn(Screenshot::primary_window()).observe(
                    move |mut event: On<'_, '_, ScreenshotCaptured>,
                          mut output: ResMut<'_, Self>,
                          mut exit: MessageWriter<'_, AppExit>| {
                        let image = std::mem::take(&mut event.image);
                        if let Err(err) = Self::png(image, &path) {
                            tracing::error!(
                                "Failed to write {}: {err}",
                                path.display()
                            );
                            exit.write(AppExit::error());
                        } else if let Some(left) = &mut output.saves_left {
                            *left -= 1;
                        }
                    },
                );
            }
            if frame > Route::END && out.saves_left == Some(0) {
                exit.write(AppExit::Success);
            }
            return;
        }
        if let Some(phase) = Route::sample(frame) {
            out.samples.push((phase, time.delta_secs_f64() * 1000.));
        }
        if frame == Route::END + 1 {
            let path = out.directory.join("frames.csv");
            if let Err(error) = out.save(&path) {
                tracing::error!("Failed to write {}: {error}", path.display());
                exit.write(AppExit::error());
            } else {
                exit.write(AppExit::Success);
            }
        }
    }

    /// Flushes all samples only after the measured route has finished.
    fn save(&self, path: &Path) -> io::Result<()> {
        let mut f = BufWriter::new(File::create(path)?);
        writeln!(f, "phase,frame_ms")?;
        for (phase, ms) in &self.samples {
            writeln!(f, "{phase},{ms:.6}")?;
        }
        f.flush()
    }
}

/// Starts a fresh game with the low shader preset, window size, seed and uncapped redraws.
fn main() -> AppExit {
    const USAGE: &str = "Usage: meadow <output-directory> [--shots]";
    let mut args = std::env::args_os().skip(1);
    let Some(directory) = args.next().map(PathBuf::from) else {
        eprintln!("{USAGE}");
        return AppExit::error();
    };
    let mut shots = None;
    for arg in args {
        match arg.to_str() {
            Some("--shots") if shots.is_none() => shots = Some(Route::SHOTS),
            _ => {
                eprintln!("{USAGE}");
                return AppExit::error();
            },
        }
    }
    if let Err(error) = fs::create_dir_all(&directory) {
        eprintln!("Cannot create {}: {error}", directory.display());
        return AppExit::error();
    }
    let mut app = App::new();
    app.add_plugins(GamePlugin);
    if shots.is_some() {
        app.insert_resource(voxel_player::HidePlayerAvatar)
            .add_systems(Startup, |mut gizmos: ResMut<'_, GizmoConfigStore>| {
                // A reticle box around the nearest crossed quad would obscure the reference plant.
                gizmos.config_mut::<DefaultGizmoConfigGroup>().0.enabled =
                    false;
            })
            .add_systems(
                Update,
                |mut roots: Query<
                    '_,
                    '_,
                    &mut Node,
                    (Added<Node>, Without<ChildOf>),
                >| {
                    for mut root in &mut roots {
                        root.display = Display::None;
                    }
                },
            )
            .add_systems(
                Last,
                (
                    Route::survey.run_if(|r: Res<'_, Route>| r.frame == 418),
                    habitat::Habitat::verify
                        .run_if(in_state(GameState::InGame)),
                ),
            );
    }
    app.insert_resource(WorldSeed(Route::SEED))
        .insert_resource(ShaderProfile::Low.options())
        .insert_resource(WinitSettings::continuous())
        .insert_resource(Output {
            directory,
            samples: Vec::with_capacity(if shots.is_none() { 480 } else { 0 }),
            saves_left: shots,
        })
        .init_resource::<Route>()
        .add_systems(
            Startup,
            |mut w: Single<'_, '_, &mut Window, With<PrimaryWindow>>| {
                w.resolution.set(960., 540.);
                w.present_mode = PresentMode::AutoNoVsync;
            },
        )
        .add_systems(
            Update,
            Route::advance
                .before(PlayerSet::Camera)
                .after(PlayerSet::Input)
                .run_if(in_state(GameState::InGame)),
        )
        .add_systems(Last, Output::collect)
        .run()
}
