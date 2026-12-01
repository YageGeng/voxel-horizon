//! Fixed-seed submerged bay benchmark. Run `cargo run --release -p voxel-game --example bay -- 4`.
//! Measures water and the full offscreen render graph after 40 warm-up and 60 measured frames.
//! Use `off` for single-sampling or `census` to count identical depths and actual optical reuse.
//! An optional second argument saves the settled view at a fixed animation time to a PNG.

#[path = "bay/depth.rs"]
mod depth;

#[path = "bay/samples.rs"]
mod samples;
use samples::Samples;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{
    app::ScheduleRunnerPlugin,
    camera::RenderTarget,
    ecs::system::SystemParam,
    prelude::*,
    render::{
        RenderPlugin,
        render_resource::{TextureFormat, TextureUsages},
        settings::{WgpuFeatures, WgpuSettings},
        view::screenshot::{Screenshot, ScreenshotCaptured},
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use voxel_assets::{Blocks, GameState, Generator, VoxelAssetsPlugin};
use voxel_render::{CameraEnvironment, VoxelRenderPlugin};
use voxel_world::{
    StreamingAnchor, StreamingConfig, StreamingStats, VoxelWorldPlugin,
};
use voxel_worldgen::TerrainGenerator;

/// Boots the production renderer and generator with one offscreen camera.
fn main() -> AppExit {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    let mode = match mode.as_deref().and_then(|v| v.to_str()) {
        None | Some("4") => BayMode::Timing(Msaa::Sample4),
        Some("off") => BayMode::Timing(Msaa::Off),
        Some("census") => BayMode::Census,
        _ => {
            eprintln!("Usage: bay [4|off|census] [capture.png]");
            return AppExit::error();
        }
    };
    let capture = args.next().map(PathBuf::from);
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                    .into(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin::from(mode))
            .disable::<WinitPlugin>(),
    )
    .add_plugins((
        ScheduleRunnerPlugin::run_loop(Duration::from_millis(1)),
        VoxelAssetsPlugin,
        VoxelRenderPlugin,
        VoxelWorldPlugin,
    ))
    .insert_resource(StreamingConfig::builder().radius(6).build())
    .insert_resource(Bay { mode, capture })
    .add_systems(OnExit(GameState::Loading), Bay::pin_seed)
    .add_systems(OnEnter(GameState::InGame), Bay::spawn)
    .add_systems(Last, Bay::timeout);
    match mode {
        BayMode::Timing(_) => Samples::register_timing(&mut app),
        BayMode::Census => depth::Census::register(&mut app),
    }
    app.run()
}

/// Timing and optical coverage use independent GPU diagnostics.
#[derive(Clone, Copy)]
enum BayMode {
    Timing(Msaa),
    Census,
}

impl BayMode {
    /// The census inspects the same four hardware samples as the adaptive water pass.
    fn msaa(self) -> Msaa {
        match self {
            Self::Timing(msaa) => msaa,
            Self::Census => Msaa::Sample4,
        }
    }
}

impl From<BayMode> for RenderPlugin {
    /// Keeps census runs reproducible on devices with and without hardware timing support.
    fn from(mode: BayMode) -> Self {
        let disabled_features = matches!(mode, BayMode::Census).then_some(
            WgpuFeatures::TIMESTAMP_QUERY
                | WgpuFeatures::TIMESTAMP_QUERY_INSIDE_PASSES
                | WgpuFeatures::TIMESTAMP_QUERY_INSIDE_ENCODERS
                | WgpuFeatures::PIPELINE_STATISTICS_QUERY,
        );
        Self {
            render_creation: WgpuSettings {
                disabled_features,
                ..default()
            }
            .into(),
            synchronous_pipeline_compilation: true,
            ..default()
        }
    }
}

/// Run settings are shared by camera setup and readback.
#[derive(Resource)]
struct Bay {
    mode: BayMode,
    capture: Option<PathBuf>,
}

impl Bay {
    const SIZE: UVec2 = UVec2::new(1280, 720);

    const WARMUP: usize = 40;

    /// Starts sampling once the streamed scene and the submerged view are ready.
    fn ready(
        stats: Res<'_, StreamingStats>,
        camera: Query<'_, '_, &CameraEnvironment, With<StreamingAnchor>>,
    ) -> bool {
        stats.initial_done && camera.single().is_ok_and(|env| env.underwater)
    }

    /// Bounds startup, hardware readback and optional screenshot waits in both modes.
    fn timeout(
        mut started: Local<'_, Option<Instant>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if started.get_or_insert_with(Instant::now).elapsed()
            > Duration::from_secs(120)
        {
            tracing::error!(
                "Timed out waiting for the submerged bay, GPU readback or screenshot"
            );
            exit.write(AppExit::error());
        }
    }

    /// Keeps the benchmark bay fixed even when a developer changes the playable world's seed.
    fn pin_seed(
        mut generator: ResMut<'_, Generator>,
        blocks: Res<'_, Blocks>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        const SEED: i32 = 20261128;
        if generator.0.config().seed == SEED {
            return;
        }
        let mut config = generator.0.config().clone();
        config.seed = SEED;
        match TerrainGenerator::new(config, &blocks.0) {
            Ok(fixed) => generator.0 = Arc::new(fixed),
            Err(error) => {
                tracing::error!(
                    "Cannot initialize benchmark seed {SEED}: {error}"
                );
                exit.write(AppExit::error());
            }
        }
    }

    /// Looks across the shipped seed's bay from just below sea level.
    fn spawn(
        mut commands: Commands<'_, '_>,
        bay: Res<'_, Self>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        let mut image = Image::new_target_texture(
            Self::SIZE.x,
            Self::SIZE.y,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        commands.spawn((
            Camera3d::default(),
            bay.mode.msaa(),
            CameraEnvironment::bundle(),
            StreamingAnchor,
            RenderTarget::Image(images.add(image).into()),
            Transform::from_xyz(31.5, 47.5, -25.5)
                .looking_to(Vec3::new(-1., 0.12, 0.1), Vec3::Y),
        ));
    }

    /// Saves the settled camera at a fixed water animation phase, outside the timing window.
    fn capture(
        path: PathBuf,
        target: Handle<Image>,
        commands: &mut Commands<'_, '_>,
        time: &mut Time,
    ) {
        *time = Time::default();
        time.advance_by(Duration::from_millis(25));
        commands.spawn(Screenshot::image(target)).observe(
            move |shot: On<'_, '_, ScreenshotCaptured>,
                  mut exit: MessageWriter<'_, AppExit>| {
                let result = shot
                    .image
                    .clone()
                    .try_into_dynamic()
                    .map_err(std::io::Error::other)
                    .and_then(|img| {
                        img.to_rgb8().save(&path).map_err(std::io::Error::other)
                    });
                if let Err(e) = result {
                    tracing::error!("Cannot save {}: {e}", path.display());
                    exit.write(AppExit::error());
                } else {
                    exit.write(AppExit::Success);
                }
            },
        );
    }
}

/// Completes the benchmark after either collector has its result.
#[derive(SystemParam)]
struct BayOutput<'w, 's> {
    bay: ResMut<'w, Bay>,
    commands: Commands<'w, 's>,
    time: ResMut<'w, Time>,
    exit: MessageWriter<'w, AppExit>,
    target: Single<'w, 's, &'static RenderTarget, With<StreamingAnchor>>,
}

impl BayOutput<'_, '_> {
    /// Saves the settled image if requested and exits after the capture completes.
    fn finish(&mut self) {
        if let Some(path) = self.bay.capture.take()
            && let RenderTarget::Image(target) = *self.target
        {
            Bay::capture(
                path,
                target.handle.clone(),
                &mut self.commands,
                &mut self.time,
            );
        } else {
            self.exit.write(AppExit::Success);
        }
    }
}
