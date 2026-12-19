//! Fixed-seed submerged bay benchmark. Run `cargo run --release -p voxel-game --example bay -- 4`.
//! Measures water and the full offscreen render graph after 40 warm-up and 60 measured frames.
//! Use `off` for single-sampling or `census` to count identical depths and actual optical reuse.
//! An optional second argument saves the settled view at a fixed animation time to a PNG.

mod depth;
mod samples;

use samples::Samples;
use std::{
    path::PathBuf,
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
use voxel_assets::VoxelAssetsPlugin;
use voxel_block::ViewMedium;
use voxel_core::{GameState, WorldSeed};
use voxel_render::{CameraEnvironment, VoxelRenderPlugin};
use voxel_scene::VoxelScenePlugin;
use voxel_world::{
    Generator, ReadVoxels, StreamingAnchor, StreamingConfig, StreamingStats,
    VoxelReader,
};
use voxel_worldgen::WaterBody;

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
        },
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
        VoxelScenePlugin,
    ))
    .insert_resource(StreamingConfig::builder().radius(6).build())
    .insert_resource(Bay {
        mode,
        capture,
        validated: false,
    })
    .insert_resource(WorldSeed(Bay::SEED))
    .add_systems(
        OnEnter(GameState::InGame),
        Bay::spawn.run_if(resource_exists::<Generator>),
    )
    .add_systems(Last, Bay::validate.run_if(in_state(GameState::InGame)))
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

// The camera and validated distances were surveyed on terrain revision 14.
const _: () = assert!(
    voxel_world::TERRAIN_REVISION == 14,
    "re-survey the bay camera and validation for the new terrain"
);

/// Run settings are shared by camera setup and readback.
#[derive(Resource)]
struct Bay {
    mode: BayMode,
    capture: Option<PathBuf>,
    validated: bool,
}

impl Bay {
    const SIZE: UVec2 = UVec2::new(1280, 720);

    const WARMUP: usize = 40;

    const SEED: i32 = 20261128;
    /// One block below the sea surface of this seed's bay.
    const EYE: Vec3 = Vec3::new(848.5, 127.5, -2451.5);
    const DIRECTION: Vec3 = Vec3::new(-0.5, 0.12, -0.87);

    /// Gates both GPU collectors on the one-time inspection of actual streamed blocks.
    fn ready(bay: Res<'_, Self>) -> bool {
        bay.validated
    }

    /// Requires a submerged camera, the near shore across the field of view, and an open seaward mouth.
    fn validate(
        mut bay: ResMut<'_, Self>,
        stats: Res<'_, StreamingStats>,
        cameras: Query<
            '_,
            '_,
            (&GlobalTransform, &CameraEnvironment),
            With<StreamingAnchor>,
        >,
        generator: Res<'_, Generator>,
        world: VoxelReader<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if bay.validated || !stats.initial_done {
            return;
        }
        let Ok((transform, env)) = cameras.single() else {
            tracing::error!(
                "Bay camera missing or ambiguous at {} for seed {}",
                Self::EYE,
                Self::SEED
            );
            exit.write(AppExit::error());
            return;
        };
        let eye = transform.translation();
        let cell = eye.floor().as_ivec3();
        let forward =
            transform.forward().as_vec3().with_y(0.).normalize_or_zero();
        let right = forward.cross(Vec3::Y);
        let view = world.view();
        let is_water = |cell| {
            view.block(cell).is_some_and(|id| {
                world.registry().block_of(id).view_medium == ViewMedium::Water
            })
        };
        let reach = |direction: Vec3| {
            let ray = direction.normalize_or_zero();
            (0..=120)
                .take_while(|d| {
                    is_water((eye + ray * *d as f32).floor().as_ivec3())
                })
                .count()
        };
        // At eye height the five near-shore rays hit land. Side rays locate both arms,
        // and the opposite ray must remain in water through the open mouth.
        let shore =
            [-0.65, -0.35, 0., 0.35, 0.65].map(|s| reach(forward + s * right));
        let arms = [reach(-right), reach(right)];
        let mouth = reach(-forward);
        // The pack's sea level is the inclusive top cell of the ocean above the eye.
        let sea = generator.0.config().sea_level;
        let water = generator.0.water_at(cell.x, cell.z);
        let depth = sea.map_or(0, |level| {
            (0..=64)
                .take_while(|dy| is_water(cell.with_y(level - *dy)))
                .count()
        });
        if !env.underwater
            || water != sea.map(|level| (WaterBody::Ocean, level))
            || depth != 7
            || shore != [26, 26, 26, 25, 26]
            || arms != [100, 106]
            || mouth < 70
        {
            tracing::error!(
                "Bay mismatch for seed {} at {} facing {}: underwater={}, water={:?}, depth={}, shore={:?}, arms={:?}, mouth={}",
                Self::SEED,
                eye,
                forward,
                env.underwater,
                water,
                depth,
                shore,
                arms,
                mouth
            );
            exit.write(AppExit::error());
            return;
        }
        tracing::info!(
            "validated bay for seed {} at {} facing {}: {} water blocks, visible shore distances {:?}, arms {:?}, open mouth {}+",
            Self::SEED,
            eye,
            transform.forward(),
            depth,
            shore,
            arms,
            mouth
        );
        bay.validated = true;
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

    /// Looks across the benchmark bay from just below sea level.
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
            Transform::from_translation(Self::EYE)
                .looking_to(Self::DIRECTION, Vec3::Y),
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
