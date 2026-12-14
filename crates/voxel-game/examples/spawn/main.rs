//! Measures the real game window at spawn. Run `cargo run -p voxel-game --example spawn`.
//! Pass `high` or `performance` to compare both budgets at the same desktop scale.
//! Pass `travel` to measure streaming while flying east from (0.5, 90, 0.5), one block per frame.
//! Combine `travel` with `native`, `faces-off` or `faces-on` for an uncapped flight on a fixed backend.
//! Pass `rear` to sample the player-controlled third-person camera at the same spawn.
//! Pass `passes` to print per-pass GPU and CPU render timings after the frame sample.
//! Pass `render-scale <x>` after a preset to override its render scale, `smaa` to switch its
//! anti-aliasing to SMAA, or `classic` to render with shaders off.
//! Pass `without <effect>` after a preset to turn that effect off and measure its cost against
//! the preset; run without an effect name to list them.
//! Pass `shot <png path>` to save the window on the thirtieth sampled frame for visual comparisons.
//! Pass `small` for a 960×540 logical window at the existing display scale.
//! Pass `novsync` to present without waiting for the display refresh, exposing the uncapped frame time.
//! Use `order` for identical direct draws in asset or distance order and `ranges` for the same indexed mesh with or without face culling.
//! Use `native` for the unmodified Bevy backend. Run `faces-off` and `faces-on` in separate processes to compare steady spawn frame rates.
//! Pass `faces` to exercise live mesh replacement and verify images, or `compare` for section culling.
mod comparison;

use std::path::PathBuf;
use std::time::Duration;

use bevy::{
    diagnostic::DiagnosticsStore,
    prelude::*,
    render::{
        diagnostic::RenderDiagnosticsPlugin,
        view::screenshot::{Screenshot, save_to_disk},
    },
    window::PrimaryWindow,
};
use voxel_core::WorldSeed;
use voxel_game::GamePlugin;
use voxel_player::{LocalPlayer, Look, PhysicsPos, PlayerSet};
use voxel_render::{
    AntiAliasing, ColoredLight, Occlusion, ShaderOptions, ShaderProfile,
    ShadowCascades, ShadowMapSize, ShaftQuality, SoftShadows, WaterReflections,
};
use voxel_scene::{FaceCulling, TerrainOrder};
use voxel_world::{Generator, StreamingStats};

/// Applies a command-line edit of the preset before it: `smaa`, `render-scale <x>`,
/// `classic`, which renders with shaders off, or `without <effect>`, which turns one effect
/// off to measure its cost.
fn edit_preset(
    options: &mut ShaderOptions,
    edit: &str,
    args: &mut impl Iterator<Item = String>,
) -> Result<(), String> {
    match edit {
        "smaa" => options.post.anti_aliasing = AntiAliasing::Smaa,
        "classic" => *options = ShaderOptions::classic(),
        "render-scale" => {
            options.post.render_scale =
                args.next().and_then(|arg| arg.parse().ok()).ok_or(
                    "render-scale takes a number, like `low render-scale 0.5`",
                )?;
        },
        _ => match args.next().unwrap_or_default().as_str() {
            "soft-shadows" => options.shadows.soft_shadows = SoftShadows::Off,
            "occlusion" => options.lighting.occlusion = Occlusion::Off,
            "colored-light" => {
                options.lighting.colored_light = ColoredLight::Off;
            },
            "light-shafts" => {
                options.atmosphere.light_shafts = ShaftQuality::Off;
            },
            "taa" => options.post.anti_aliasing = AntiAliasing::Off,
            "bloom" => options.post.bloom = 0.0,
            "sharpening" => options.post.sharpening = 0.0,
            "upscaling" => options.post.render_scale = 1.0,
            "ambient" => options.lighting.ambient = false,
            "held-light" => options.lighting.held_light = false,
            "shadow-detail" => options.shadows.map_size = ShadowMapSize::S2048,
            "cascades" => options.shadows.cascades = ShadowCascades::Two,
            "reflections" => options.water.reflections = WaterReflections::Sky,
            "fog-layers" => {
                options.atmosphere.cave_fog = false;
                options.atmosphere.morning_mist = false;
                options.atmosphere.sun_glow = false;
            },
            _ => {
                return Err("without expects soft-shadows, occlusion, colored-light, \
                    light-shafts, taa, bloom, sharpening, upscaling, ambient, held-light, \
                    shadow-detail, cascades, reflections or fog-layers"
                    .into());
            },
        },
    }
    Ok(())
}

/// Runs the normal game with an optional shader preset override and a bounded frame sample.
fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins(GamePlugin)
        .insert_resource(WorldSeed(20_261_128));
    let mut compare = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Ok(profile) = arg.parse::<ShaderProfile>() {
            app.insert_resource(profile.options());
            continue;
        }
        match arg.as_str() {
            "shot" => {
                let Some(path) = args.next() else {
                    eprintln!("shot expects an output png path");
                    return AppExit::error();
                };
                app.insert_resource(ShotPath(PathBuf::from(path)));
            },
            "compare" => compare = Some(comparison::Comparison::Sections),
            "order" => compare = Some(comparison::Comparison::Order),
            "native" => {
                compare = Some(comparison::Comparison::Spawn(
                    FaceCulling::Disabled,
                    TerrainOrder::Native,
                ))
            },
            "ranges" => compare = Some(comparison::Comparison::Ranges),
            "faces" => compare = Some(comparison::Comparison::Faces),
            "faces-off" => {
                compare = Some(comparison::Comparison::Spawn(
                    FaceCulling::Disabled,
                    TerrainOrder::Near,
                ))
            },
            "faces-on" => {
                compare = Some(comparison::Comparison::Spawn(
                    FaceCulling::Enabled,
                    TerrainOrder::Near,
                ))
            },
            "travel" => {
                app.init_resource::<Travel>()
                    .add_systems(
                        Update,
                        Travel::advance.before(PlayerSet::Camera),
                    )
                    .add_systems(
                        Last,
                        Travel::report
                            .after(SpawnFrames::sample)
                            .run_if(resource_exists::<Generator>),
                    );
            },
            "rear" => {
                app.insert_resource(voxel_player::PlayerView::Rear);
            },
            "without" | "smaa" | "render-scale" | "classic" => {
                let Some(mut options) =
                    app.world_mut().get_resource_mut::<ShaderOptions>()
                else {
                    eprintln!("{arg} follows a preset, like `ultra {arg} ...`");
                    return AppExit::error();
                };
                if let Err(error) = edit_preset(&mut options, &arg, &mut args) {
                    eprintln!("{error}");
                    return AppExit::error();
                }
            },
            "passes" => {
                app.add_plugins(RenderDiagnosticsPlugin);
            },
            "small" => {
                app.add_systems(Startup, SpawnFrames::small_window);
            },
            "fullscreen" => {
                app.add_systems(Startup, SpawnFrames::fullscreen);
            },
            "novsync" => {
                app.add_systems(Startup, SpawnFrames::uncapped);
            },
            _ => {
                eprintln!(
                    "Usage: spawn [compare|order|native|ranges|faces|faces-off|faces-on] [low|medium|high|ultra] [small|fullscreen] [novsync] [without <effect>] [rear] [passes] [travel] [shot <png>]"
                );
                return AppExit::error();
            },
        }
    }
    // Fixed spawn layouts only pick the backend and lift the refresh-rate cap, so they can fly too;
    // paired A/B comparisons place their own cameras.
    if compare.is_some_and(|c| !matches!(c, comparison::Comparison::Spawn(..)))
        && (app.world().contains_resource::<Travel>()
            || app.world().get_resource::<voxel_player::PlayerView>()
                == Some(&voxel_player::PlayerView::Rear))
    {
        eprintln!(
            "Fixed-view comparisons own the lens and cannot be combined with travel or rear."
        );
        return AppExit::error();
    }
    if let Some(comparison) = compare {
        app.add_plugins(comparison);
    } else {
        app.add_systems(Last, SpawnFrames::sample);
    }
    app.add_systems(Update, SpawnFrames::face_canopy).run()
}

/// Destination of the single screenshot taken during the frame sample.
#[derive(Resource)]
struct ShotPath(PathBuf);

/// Repeats a horizontal flight at a fixed height, independent of local ground shape or frame rate.
#[derive(Default, Resource)]
struct Travel {
    settled_frames: usize,
}

impl Travel {
    /// Holds the camera still for sixty frames, then flies through the same columns on every run.
    fn advance(
        mut state: ResMut<'_, Self>,
        stats: Res<'_, StreamingStats>,
        mut players: Query<
            '_,
            '_,
            (&mut PhysicsPos, &mut Look),
            With<LocalPlayer>,
        >,
    ) {
        if !stats.initial_done {
            return;
        }
        let Ok((mut pos, mut look)) = players.single_mut() else {
            return;
        };
        let step = state.settled_frames.saturating_sub(60);
        let feet = Vec3::new(0.5 + step as f32, 90., 0.5);
        pos.prev = feet;
        pos.curr = feet;
        look.yaw = -std::f32::consts::FRAC_PI_2;
        look.pitch = -0.28;
        state.settled_frames += 1;
    }

    /// Records plan occupancy beside the completed flight's wall-clock timings.
    fn report(
        travel: Res<'_, Self>,
        generator: Res<'_, Generator>,
        mut exits: MessageReader<'_, '_, AppExit>,
    ) {
        if exits.read().any(|e| *e == AppExit::Success) {
            let cache = generator.0.erosion_cache_stats();
            let last_x = travel.settled_frames.saturating_sub(61) as f32 + 0.5;
            println!(
                "seed {}, eastward flight x=0.5..{last_x}, feet y=90 z=0.5, regional erosion cache {} resident plans, {} peak plans, {} builds",
                generator.0.config().seed,
                cache.entries,
                cache.peak_entries,
                cache.builds
            );
        }
    }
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

    /// Covers the whole monitor at its native resolution, which frame budgets are set for.
    fn fullscreen(
        mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>,
    ) {
        window.mode = bevy::window::WindowMode::BorderlessFullscreen(
            bevy::window::MonitorSelection::Current,
        );
    }

    /// Presents immediately so the sample measures the frame rather than the refresh interval.
    fn uncapped(mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>) {
        window.present_mode = bevy::window::PresentMode::AutoNoVsync;
    }

    /// Face the wooded hillside at the shipped spawn instead of the adjacent dirt wall.
    fn face_canopy(mut players: Query<'_, '_, &mut Look, Added<Look>>) {
        for mut look in &mut players {
            look.yaw = std::f32::consts::PI;
        }
    }

    /// Reports throughput and tail latency for the same 180 consecutive frames.
    #[allow(clippy::too_many_arguments)]
    fn sample(
        mut samples: Local<'_, Self>,
        stats: Option<Res<'_, StreamingStats>>,
        time: Res<'_, Time<Real>>,
        window: Single<'_, '_, &Window, With<PrimaryWindow>>,
        options: Res<'_, ShaderOptions>,
        diagnostics: Res<'_, DiagnosticsStore>,
        meshes: Query<'_, '_, &ViewVisibility, With<Mesh3d>>,
        shot: Option<Res<'_, ShotPath>>,
        mut commands: Commands<'_, '_>,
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
        // One capture mid-sample keeps the timing window intact apart from a single readback.
        if frames.len() == 30
            && let Some(shot) = &shot
        {
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(shot.0.clone()));
        }
        if let Ok(frames) =
            <&mut [Duration; 180]>::try_from(frames.as_mut_slice())
        {
            let elapsed: Duration = frames.iter().sum();
            frames.sort_unstable();
            let ms = |frame: Duration| frame.as_secs_f64() * 1000.;
            println!(
                "{:?} at {}x{} (scale {}), {} frames: {:.1} FPS, median {:.2} ms, P95 {:.2} ms",
                options.profile(),
                window.physical_width(),
                window.physical_height(),
                window.scale_factor(),
                frames.len(),
                frames.len() as f64 / elapsed.as_secs_f64(),
                ms(frames[89]),
                ms(frames[170]),
            );
            // Draw submission cost scales with mesh entities, so report how many exist and are in view.
            let visible = meshes.iter().filter(|v| v.get()).count();
            println!(
                "  mesh entities: {} total, {} visible to some view",
                meshes.iter().len(),
                visible
            );
            // Per-pass render timings exist only when `passes` added the render diagnostics.
            for d in diagnostics.iter() {
                let path = d.path().as_str();
                if (path.ends_with("elapsed_gpu")
                    || path.ends_with("elapsed_cpu"))
                    && let Some(avg) = d.average()
                {
                    println!("  {path}: {avg:.3} ms");
                }
            }
            exit.write(AppExit::Success);
        }
    }
}
