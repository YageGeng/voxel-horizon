//! A real graphics adapter and shipped materials over a deterministic chunk neighborhood.
use std::sync::{Arc, Once, mpsc};
use std::time::{Duration, Instant};

use bevy::app::PluginsState;
use bevy::camera::{
    Exposure, RenderTarget, ScalingMode, visibility::RenderLayers,
};
use bevy::color::ColorToComponents;
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::render_resource::{PollType, TextureFormat, TextureUsages};
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice};
use bevy::render::settings::{WgpuFeatures, WgpuSettings};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{
    RenderApp, RenderPlugin, error_handler::RenderErrorHandler,
};
use bevy::time::TimeUpdateStrategy;
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use bevy_hanabi::ParticleEffect;
use voxel_assets::{Blocks, ContentFailure, VoxelAssetsPlugin};
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_core::{AfterLoading, GameState};
use voxel_particles::{Debris, MiningDebris, WorldParticlePlugin};
use voxel_render::VoxelRenderPlugin;
use voxel_scene::VoxelScenePlugin;
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, StreamingAnchor,
    StreamingConfig, VoxelWorld,
};

/// The only visible surfaces belong to particle batches; the chunks still drive lighting and physics.
#[derive(typed_builder::TypedBuilder)]
pub(super) struct Scene {
    pub(super) app: App,
    target: Handle<Image>,
    camera: Entity,
    center: Vec2,
    height: f32,
}

impl Scene {
    /// Builds the production renderer and loads the complete content pack before seeding a world.
    #[expect(
        clippy::panic,
        reason = "GPU validation errors fail this renderer test immediately"
    )]
    pub(super) fn new(synchronous_pipeline_compilation: bool) -> Self {
        let mut app = App::new();
        static LOGGING: Once = Once::new();
        LOGGING.call_once(|| {
            app.add_plugins(bevy::log::LogPlugin::default());
        });
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets").into(),
                    ..default()
                })
                .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
                .set(RenderPlugin {
                    // Exercise ordinary texture arrays on the same feature set as the game.
                    render_creation: WgpuSettings {
                        disabled_features: Some(WgpuFeatures::TEXTURE_BINDING_ARRAY),
                        ..default()
                    }.into(),
                    synchronous_pipeline_compilation,
                    ..default()
                })
                .disable::<bevy::log::LogPlugin>()
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>(),
        )
        .add_plugins((VoxelAssetsPlugin, VoxelRenderPlugin, VoxelScenePlugin, WorldParticlePlugin))
        .insert_resource(AfterLoading(GameState::Title))
        .insert_resource(StreamingConfig::builder().radius(0).max_in_flight(0).build())
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_micros(1)))
        .insert_resource(RenderErrorHandler(|err, _, _| {
            panic!("particle GPU validation: {}", err.description);
        }))
        .add_systems(PostUpdate, |mut commands: Commands<'_, '_>, added: Query<'_, '_, Entity, (Added<Mesh3d>, Without<Debris>)>| {
            for id in &added {
                commands.entity(id).insert(RenderLayers::none());
            }
        });
        let limit = Instant::now() + Duration::from_secs(60);
        while app.plugins_state() == PluginsState::Adding {
            assert!(
                Instant::now() < limit,
                "renderer initialization timed out"
            );
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        while app.world().resource::<State<GameState>>().get()
            != &GameState::Title
        {
            assert!(Instant::now() < limit, "pack loading timed out");
            assert!(
                !app.world().contains_resource::<ContentFailure>(),
                "production content failed to load"
            );
            app.update();
        }
        let adapter = app.world().resource::<RenderAdapterInfo>();
        eprintln!(
            "particle test adapter: {} ({:?}, {:?})",
            adapter.name, adapter.device_type, adapter.backend
        );
        let mut image = Image::new_target_texture(
            256,
            256,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let world = app.world_mut();
        let target = world.resource_mut::<Assets<Image>>().add(image);
        let camera = world
            .spawn((
                Camera3d::default(),
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(
                        1., 0., 1.,
                    )),
                    ..default()
                },
                Msaa::Off,
                // The production camera's exposure, at which custom light keeps its tuned level.
                Exposure {
                    ev100: voxel_render::EyeAdaptation::BASE_EV,
                },
                Tonemapping::None,
                DebandDither::Disabled,
                RenderTarget::Image(target.clone().into()),
            ))
            .id();
        world.spawn((StreamingAnchor, Transform::from_xyz(16., 16., 16.)));
        let mut scene = Self::builder()
            .app(app)
            .target(target)
            .camera(camera)
            .center(Vec2::ZERO)
            .height(1.)
            .build();
        scene.enter();
        scene.look(Vec2::new(16.5, 16.5), 2.);
        scene
    }

    /// Seeds nine complete columns so the production mesher can publish the center's light field.
    pub(super) fn enter(&mut self) {
        let stone = self.state("stone");
        let fence = self.state("oak_fence");
        let slab = self.state("stone_slab");
        let air = Arc::new(Chunk::Uniform(BlockId::AIR));
        let mut center = Chunk::Uniform(BlockId::AIR);
        for z in 0..32 {
            for x in 0..32 {
                center.set(
                    LocalPos::new(x, 20, z)
                        .expect("roof is in the center chunk"),
                    stone,
                );
                center.set(
                    LocalPos::new(x, 15, z)
                        .expect("floor is in the center chunk"),
                    slab,
                );
            }
        }
        center.set(
            LocalPos::new(16, 15, 16).expect("fence is in the center chunk"),
            fence,
        );
        let center = Arc::new(center);
        let world = self.app.world_mut();
        for x in -1..=1 {
            for z in -1..=1 {
                for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                    let pos = ChunkPos(IVec3::new(x, y, z));
                    let data = Arc::clone(if pos.0 == IVec3::ZERO {
                        &center
                    } else {
                        &air
                    });
                    let id = world
                        .spawn((
                            ChunkEntity,
                            ChunkCoord(pos),
                            ChunkData(data),
                            Transform::from_translation(pos.origin().as_vec3()),
                        ))
                        .id();
                    world.resource_mut::<ChunkMap>().0.insert(pos, id);
                }
            }
        }
        world
            .resource_mut::<NextState<GameState>>()
            .set(GameState::InGame);
        self.frames(3, Duration::from_micros(1));
    }

    /// Returns the default baked state from the same pack used by the running world.
    pub(super) fn state(&self, name: &str) -> BlockId {
        let registry = &self.app.world().resource::<Blocks>().0;
        registry.default_state(
            registry
                .block_by_name(name)
                .expect("fixture block is in the pack"),
        )
    }

    /// Moves the orthographic camera so readback pixels map linearly onto world X and Y.
    pub(super) fn look(&mut self, center: Vec2, height: f32) {
        self.center = center;
        self.height = height;
        self.app.world_mut().entity_mut(self.camera).insert((
            Transform::from_translation(center.extend(25.)),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: height,
                },
                ..OrthographicProjection::default_3d()
            }),
        ));
    }

    /// Observes the same top faces that the pack marks for biome tint on grass.
    pub(super) fn look_down(&mut self, at: Vec3, height: f32) {
        self.look(at.xz(), height);
        self.app.world_mut().entity_mut(self.camera).insert(
            Transform::from_translation(at + Vec3::Y * 5.)
                .looking_at(at, Vec3::NEG_Z),
        );
    }

    /// Changes only the background, so transparent fragments can be compared pixel for pixel.
    pub(super) fn background(&mut self, color: Color) {
        self.app
            .world_mut()
            .get_mut::<Camera>(self.camera)
            .expect("active fixture camera")
            .clear_color = ClearColorConfig::Custom(color);
    }

    /// Advances real update and render schedules and waits for completion on the graphics device.
    pub(super) fn frames(&mut self, n: usize, delta: Duration) {
        self.app
            .insert_resource(TimeUpdateStrategy::ManualDuration(delta));
        for _ in 0..n {
            self.app.update();
            self.app
                .sub_app(RenderApp)
                .world()
                .resource::<RenderDevice>()
                .poll(PollType::wait_indefinitely())
                .expect("GPU completion");
        }
    }

    /// Changes the world through its normal edit API so collision, illumination and remeshing all see the edit.
    pub(super) fn set(&mut self, cell: IVec3, state: BlockId) {
        self.app
            .world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, state)
            })
            .expect("world system")
            .expect("loaded cell");
    }

    /// Emits exactly the gameplay event, including its independent per-burst parameters.
    pub(super) fn emit(&mut self, event: MiningDebris) {
        self.app.world_mut().trigger(event);
    }

    /// Counts active native emitters, excluding any empty instances retained in the reuse pool.
    pub(super) fn emitters(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<&ParticleEffect, With<Debris>>()
            .iter(world)
            .count()
    }

    /// Captures one frame, holding simulation practically still during asynchronous screenshot delivery.
    pub(super) fn capture(&mut self) -> Samples {
        self.capture_with_step(Duration::from_micros(1))
    }

    /// Reads actual GPU output with the requested simulation step on every frame, including delivery frames.
    pub(super) fn capture_with_step(&mut self, step: Duration) -> Samples {
        let (tx, rx) = mpsc::channel();
        let center = self.center;
        let height = self.height;
        let clear = self
            .app
            .world()
            .get::<Camera>(self.camera)
            .expect("active fixture camera")
            .clear_color;
        self.app
            .world_mut()
            .spawn(Screenshot::image(self.target.clone()))
            .observe(move |image: On<'_, '_, ScreenshotCaptured>| {
                let image = &image.image;
                let corner = image
                    .get_color_at(0, 0)
                    .expect("target has a corner")
                    .to_srgba()
                    .to_vec3();
                assert!(
                    matches!(clear, ClearColorConfig::Custom(color) if corner.abs_diff_eq(color.to_srgba().to_vec3(), 0.02)),
                    "unexpected corner {corner}"
                );
                let extent = image.size().as_vec2();
                let mut samples = Samples {
                    pixels: Vec::new(),
                    image: image.clone(),
                };
                for y in 0..image.height() {
                    for x in 0..image.width() {
                        let rgb = image
                            .get_color_at(x, y)
                            .expect("pixel is in the readback")
                            .to_srgba()
                            .to_vec3();
                        if !rgb.abs_diff_eq(corner, 0.02) {
                            let uv =
                                (Vec2::new(x as f32, y as f32) + 0.5) / extent;
                            samples.pixels.push((
                                center
                                    + (uv - 0.5) * Vec2::new(height, -height),
                                rgb,
                            ));
                        }
                    }
                }
                tx.send(samples).expect("receiver is alive");
            });
        let limit = Instant::now() + Duration::from_secs(15);
        loop {
            let start = Instant::now();
            self.frames(1, step);
            // A nominal 60 Hz cold start allows background pipeline workers real wall time to progress.
            std::thread::sleep(step.saturating_sub(start.elapsed()));
            if let Ok(samples) = rx.try_recv() {
                return samples;
            }
            assert!(Instant::now() < limit, "particle readback timed out");
        }
    }

    /// Repeats observations only while the real engine prepares shaders, textures or asynchronous light fields.
    pub(super) fn wait_image(
        &mut self,
        stage: &str,
        accept: impl Fn(&Samples) -> bool,
    ) -> Samples {
        let limit = Instant::now() + Duration::from_secs(12);
        loop {
            let image = self.capture();
            if accept(&image) {
                return image;
            }
            assert!(
                Instant::now() < limit,
                "{stage}: timed out with {} particle pixels; bounds {:?}, brightness {}",
                image.pixels.len(),
                image.y_extent(),
                image.mean_light()
            );
        }
    }
}

/// Projected particle samples on the otherwise uniform framebuffer.
pub(super) struct Samples {
    pub(super) pixels: Vec<(Vec2, Vec3)>,
    image: Image,
}

impl Samples {
    /// Vertical interval occupied by visible particles in world coordinates.
    pub(super) fn y_extent(&self) -> (f32, f32) {
        self.pixels.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY),
            |(min, max), (point, _)| (min.min(point.y), max.max(point.y)),
        )
    }

    /// Mean encoded brightness independent of the number of rasterized fragment pixels.
    pub(super) fn mean_light(&self) -> f32 {
        self.pixels
            .iter()
            .map(|(_, color)| color.element_sum() / 3.)
            .sum::<f32>()
            / self.pixels.len().max(1) as f32
    }
    /// Counts covered pixels that keep part of a changed background while remaining visible on both.
    pub(super) fn blended_with(&self, black: &Self) -> usize {
        let (purple, _) = self
            .image
            .data
            .as_deref()
            .expect("magenta readback")
            .as_chunks::<4>();
        let (black, _) = black
            .image
            .data
            .as_deref()
            .expect("black readback")
            .as_chunks::<4>();
        // A change in red and blue with green held steady identifies partial coverage of magenta.
        purple
            .iter()
            .zip(black)
            .filter(|([red, green, blue, _], [br, bg, bb, _])| {
                *green > 12
                    && *bg > 12
                    && red.abs_diff(*br) > 18
                    && blue.abs_diff(*bb) > 18
                    && green.abs_diff(*bg) <= 3
            })
            .count()
    }

    /// Writes the observed framebuffer when a caller asks for visual evidence.
    pub(super) fn save(&self, name: &str) {
        if let Some(dir) = std::env::var_os("VOXEL_PARTICLE_CAPTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).expect("capture directory");
            self.image
                .clone()
                .try_into_dynamic()
                .expect("RGBA readback")
                .save(dir.join(format!("{name}.png")))
                .expect("write GPU image");
        }
    }
}
