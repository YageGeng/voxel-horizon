//! Captures a generated shore and measures the transparent GPU pass against hidden water meshes.
//!
//! `cargo run -p voxel-game --example shoreline -- [output-directory]`
//! requires a timestamp-capable GPU and defaults to `target/shoreline`.

mod coast;

use coast::Coast;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::camera::visibility::RenderLayers;
use bevy::diagnostic::DiagnosticsStore;
use bevy::ecs::system::SystemParam;
use bevy::image::ImageFormat;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::diagnostic::RenderDiagnosticsPlugin;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use voxel_assets::VoxelAssetsPlugin;
use voxel_core::{GameState, WeatherKind, WorldSeed};
use voxel_render::{SkyClouds, VoxelRenderPlugin};
use voxel_scene::{ChunkMeshes, VoxelScenePlugin, WeatherPreset};
use voxel_world::StreamingConfig;

/// Runs the production render and streaming plugins with one offscreen camera.
fn main() -> AppExit {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = std::env::args_os()
        .nth(1)
        .map_or_else(|| workspace.join("target/shoreline"), PathBuf::from);
    if let Err(err) = fs::create_dir_all(&output) {
        eprintln!(
            "Cannot create shoreline output directory {}: {err}",
            output.display()
        );
        return AppExit::error();
    }
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: workspace
                        .join("assets")
                        .to_string_lossy()
                        .into_owned(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<WinitPlugin>(),
        )
        .add_plugins((
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(1)),
            RenderDiagnosticsPlugin,
            VoxelAssetsPlugin,
            VoxelRenderPlugin,
            VoxelScenePlugin,
        ))
        .insert_resource(WorldSeed(Coast::SEED))
        // Clear weather never spawns blended rain, and keeps the frames reproducible.
        .insert_resource(WeatherPreset(Some(WeatherKind::Clear)))
        .insert_resource(StreamingConfig::builder().radius(6).build())
        .add_systems(
            OnEnter(GameState::InGame),
            Scene::spawn
                .with_input(output)
                .run_if(resource_exists::<voxel_world::Generator>),
        )
        .add_systems(
            Update,
            Scene::hide_clouds.run_if(in_state(GameState::InGame)),
        )
        .add_systems(Last, Samples::collect.run_if(in_state(GameState::InGame)))
        .run()
}

/// Output state confirmed by the asynchronous screenshot callbacks for this run.
struct Captures {
    directory: PathBuf,
    saved: usize,
}

impl Captures {
    /// Encodes the current GPU image as RGB and counts it only after the PNG writer flushes.
    fn save(&mut self, image: Image, name: &str) -> io::Result<()> {
        let png = ImageFormat::Png
            .as_image_crate_format()
            .ok_or_else(|| io::Error::other("PNG encoder unavailable"))?;
        let rgb = image
            .try_into_dynamic()
            .map_err(io::Error::other)?
            .into_rgb8();
        let path = self.directory.join(name);
        let mut file = BufWriter::new(File::create(&path)?);
        rgb.write_to(&mut file, png).map_err(io::Error::other)?;
        file.flush()?;
        self.saved += 1;
        tracing::info!("Saved shoreline screenshot {}", path.display());
        Ok(())
    }
}

/// Render target and wall-clock deadline for the GPU readback.
#[derive(Resource)]
struct Scene {
    target: Handle<Image>,
    captures: Captures,
    started: Instant,
}

impl Scene {
    /// Places the anchor and camera above the default seed's gravel beach, looking across the shoreline transect.
    fn spawn(
        InMut(output): InMut<'_, PathBuf>,
        mut commands: Commands<'_, '_>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        let mut image = Image::new_target_texture(
            1280,
            720,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target = images.add(image);
        // Keep camera framing and the terrain it must cover together.
        commands.spawn(Coast::camera(target.clone()));
        commands.insert_resource(Self {
            target,
            captures: Captures {
                directory: output.clone(),
                saved: 0,
            },
            started: Instant::now(),
        });
    }

    /// Moves the cloud layer off the capture camera's render layer. Even clear
    /// skies blend clouds in the transparent pass, which must time water alone.
    fn hide_clouds(
        mut commands: Commands<'_, '_>,
        clouds: Query<'_, '_, Entity, Added<SkyClouds>>,
    ) {
        for cloud in &clouds {
            commands.entity(cloud).insert(RenderLayers::layer(1));
        }
    }

    /// Sets the shader clock only for this screenshot before extraction; normal time resumes next frame.
    fn capture(
        &self,
        commands: &mut Commands<'_, '_>,
        time: &mut Time,
        ms: u64,
        name: &'static str,
    ) {
        *time = Time::default();
        time.advance_by(Duration::from_millis(ms));
        commands
            .spawn(Screenshot::image(self.target.clone()))
            .observe(
                move |event: On<'_, '_, ScreenshotCaptured>,
                      mut scene: ResMut<'_, Scene>,
                      mut exit: MessageWriter<'_, AppExit>| {
                    if let Err(err) =
                        scene.captures.save(event.image.clone(), name)
                    {
                        tracing::error!(
                            "Cannot write shoreline screenshot {}: {err}",
                            scene.captures.directory.join(name).display()
                        );
                        exit.write(AppExit::error());
                    }
                },
            );
    }
}

/// Production state read together once per GPU readback.
#[derive(SystemParam)]
struct Readback<'w, 's> {
    coast: Coast<'w, 's>,
    diagnostics: Res<'w, DiagnosticsStore>,
    chunks: Query<'w, 's, &'static ChunkMeshes>,
}

/// One stream of distinct, completed readbacks across four visible/hidden/hidden/visible epochs.
#[derive(Default)]
struct Samples {
    last: Option<Instant>,
    readbacks: usize,
    passes: Vec<(f64, Option<f64>)>,
}

impl Samples {
    const WARMUP: usize = 80;
    const COUNT: usize = 120;
    const EPOCH: usize = Self::WARMUP + Self::COUNT;

    /// Writes all pass timings, including absent draws, and the unrounded samples' pooled quantiles.
    fn save(&self, directory: &Path) -> io::Result<()> {
        let mut csv =
            BufWriter::new(File::create(directory.join("samples.csv"))?);
        writeln!(csv, "epoch,readback,opaque_ms,transparent_ms")?;
        let mut water = Vec::new();
        for (n, (opaque, transparent)) in self.passes.iter().enumerate() {
            let epoch = n / Self::COUNT;
            let frame = Self::WARMUP + n % Self::COUNT + 1;
            if let Some(ms) = transparent {
                water.push(*ms);
                writeln!(csv, "{epoch},{frame},{opaque},{ms}")?;
            } else {
                writeln!(csv, "{epoch},{frame},{opaque},")?;
            }
        }
        csv.flush()?;
        water.sort_by(f64::total_cmp);
        let n = water.len();
        let value = |i| {
            water
                .get(i)
                .copied()
                .ok_or_else(|| io::Error::other("missing GPU timings"))
        };
        let median = (value((n.saturating_sub(1)) / 2)? + value(n / 2)?) / 2.0;
        let p95 = value((95 * n).div_ceil(100).saturating_sub(1))?;
        let summary = format!(
            "main_transparent_pass_3d/elapsed_gpu median {median:.5} ms, p95 {p95:.5} ms across {n} visible frames. Pass absent in {} hidden frames.\n",
            self.passes.len() - n,
        );
        fs::write(directory.join("summary.txt"), &summary)?;
        println!("{} Results in {}", summary.trim(), directory.display());
        Ok(())
    }

    /// Awaits settled terrain and fresh GPU results, captures the shore, and switches visibility in place.
    fn collect(
        mut state: Local<'_, Self>,
        mut commands: Commands<'_, '_>,
        scene: Res<'_, Scene>,
        readback: Readback<'_, '_>,
        mut time: ResMut<'_, Time>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if scene.started.elapsed() >= Duration::from_secs(420) {
            tracing::error!(
                "Shoreline probe timed out waiting for streaming or hardware GPU timestamps"
            );
            exit.write(AppExit::error());
            return;
        }
        if state.readbacks == 4 * Self::EPOCH {
            // Only this run's write callbacks can acknowledge these three captures.
            if scene.captures.saved != 3 {
                return;
            }
            if let Err(err) = state.save(&scene.captures.directory) {
                tracing::error!(
                    "Cannot write shoreline measurements to {}: {err}",
                    scene.captures.directory.display()
                );
                exit.write(AppExit::error());
                return;
            }
            exit.write(AppExit::Success);
            return;
        }
        if !readback.coast.streaming.initial_done {
            return;
        }
        // Each set of GPU pass statistics from one frame has a common readback timestamp.
        let latest = |suffix| {
            readback
                .diagnostics
                .iter()
                .find(|d| d.path().as_str().ends_with(suffix))
                .and_then(|d| d.measurement())
        };
        let Some(opaque) = latest("main_opaque_pass_3d/elapsed_gpu") else {
            return;
        };
        if state.last == Some(opaque.time) {
            return;
        }
        if state.readbacks == 0 {
            if let Err(reason) = readback.coast.validate() {
                tracing::error!(
                    "Shoreline capture at {} failed terrain validation: {reason}",
                    Coast::EYE
                );
                exit.write(AppExit::error());
                return;
            }
            tracing::info!(
                "Verified shoreline water, beach and sediment at {}",
                Coast::TARGET
            );
        }
        state.last = Some(opaque.time);
        let epoch = state.readbacks / Self::EPOCH;
        let frame = state.readbacks % Self::EPOCH + 1;
        state.readbacks += 1;
        let visible = epoch == 0 || epoch == 3;
        let shot = match (epoch, frame) {
            (0, 20) => Some((25, "shore-frame-0.png")),
            (0, 36) => Some((625, "shore-frame-4.png")),
            (1, 20) => Some((25, "shore-hidden.png")),
            _ => None,
        };
        if let Some((ms, name)) = shot {
            scene.capture(&mut commands, &mut time, ms, name);
        }

        if frame > Self::WARMUP {
            // An empty transparent draw list produces no pass. Ignore diagnostics retained from older frames.
            let transparent = latest("main_transparent_pass_3d/elapsed_gpu")
                .filter(|m| m.time == opaque.time);
            if transparent.is_some() != visible {
                tracing::error!(
                    "Unexpected transparent pass in epoch {epoch}, readback {frame}, expected visibility {visible}"
                );
                exit.write(AppExit::error());
                return;
            }
            state
                .passes
                .push((opaque.value, transparent.map(|m| m.value)));
        }
        if frame == Self::EPOCH && (epoch == 0 || epoch == 2) {
            // Water is the only translucent geometry emitted by the default world generator.
            let mut count = 0;
            for child in readback.chunks.iter().filter_map(|c| c.translucent) {
                let visibility = if visible {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                };
                commands.entity(child).insert(visibility);
                count += 1;
            }
            tracing::info!(
                "Set {} water meshes visible={} after epoch {}",
                count,
                !visible,
                epoch
            );
        }
    }
}
