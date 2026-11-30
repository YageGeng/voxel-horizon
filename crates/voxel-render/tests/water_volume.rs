//! Offscreen readback of opaque walls and production voxel glass through streamed water.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use bevy::app::PluginsState;
use bevy::asset::RenderAssetUsages;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::render_resource::{
    Extent3d, PipelineCache, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::storage::ShaderBuffer;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{RenderApp, RenderPlugin};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use voxel_assets::{BlockTextures, GameState};
use voxel_block::Aabb;
use voxel_render::{
    CameraEnvironment, VoxelMaterials, VoxelRenderPlugin, WaterRegion,
};

/// Every camera sees the same two colored panes and white wall at the same time.
#[derive(Clone, Copy, Debug)]
enum View {
    Dry,
    Perspective(Msaa, f32),
    Orthographic(Msaa, f32),
}

impl View {
    const SIZE: u32 = 65;
    const CENTER: u32 = Self::SIZE / 2;
    // Left sees only the wall, center sees the red pane, and right sees both panes.
    const SAMPLE_X: [u32; 3] =
        [Self::CENTER - 21, Self::CENTER, Self::CENTER + 7];
    const FOV: f32 = std::f32::consts::FRAC_PI_4;

    /// Creates a separate readback target per view to exercise the shared material's camera state.
    fn spawn(self, world: &mut World) -> (Self, Entity, Handle<Image>) {
        let mut image = Image::new_target_texture(
            Self::SIZE,
            Self::SIZE,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target = world.resource_mut::<Assets<Image>>().add(image);
        let perspective = |near| {
            Projection::Perspective(PerspectiveProjection {
                near,
                fov: Self::FOV,
                ..default()
            })
        };
        let (msaa, projection) = match self {
            Self::Dry => (Msaa::Off, perspective(0.1)),
            Self::Perspective(msaa, near) => (msaa, perspective(near)),
            Self::Orthographic(msaa, near) => (
                msaa,
                Projection::Orthographic(OrthographicProjection {
                    near,
                    scaling_mode: ScalingMode::FixedVertical {
                        viewport_height: 1.0,
                    },
                    ..OrthographicProjection::default_3d()
                }),
            ),
        };
        let underwater = !matches!(self, Self::Dry);
        let entity = world
            .spawn((
                Camera3d::default(),
                projection,
                CameraEnvironment { underwater },
                msaa,
                Tonemapping::None,
                DebandDither::Disabled,
                RenderTarget::Image(target.clone().into()),
                Transform::from_xyz(
                    0.0,
                    0.0,
                    if underwater { 0.0 } else { 1.01 },
                ),
            ))
            .id();
        (self, entity, target)
    }

    /// Compares linear RGB with back-to-front alpha composition along each of the three sightlines.
    fn check(self, samples: [Vec3; 3], paths: [f32; 3], stage: &str) {
        let [near, far, wall] = if matches!(self, Self::Dry) {
            [0.0; 3]
        } else {
            paths
        };
        for (panes, (x, sample)) in
            Self::SAMPLE_X.into_iter().zip(samples).enumerate()
        {
            // Every interval is bounded by z planes, so off-axis perspective paths scale by 1 / cos(theta).
            let scale = if matches!(self, Self::Perspective(_, _)) {
                let ndc_x =
                    (x as f32 - Self::CENTER as f32) * 2.0 / Self::SIZE as f32;
                (ndc_x * (Self::FOV * 0.5).tan()).hypot(1.0)
            } else {
                1.0
            };
            let attenuate = |color: Vec3, path: f32| {
                Vec3::new(0.01002, 0.14732, 0.22341)
                    .lerp(color, (-0.075 * path * scale).exp())
            };
            let mut expected = attenuate(Vec3::ONE, wall);
            if panes == 2 {
                expected =
                    expected.lerp(attenuate(Vec3::Z, far), 192.0 / 255.0);
            }
            if panes >= 1 {
                expected =
                    expected.lerp(attenuate(Vec3::X, near), 160.0 / 255.0);
            }
            assert!(
                sample.abs_diff_eq(expected, 0.012),
                "{stage} {self:?} pixel {x} through {panes} panes: {sample}, expected {expected}"
            );
        }
    }
}

/// Keeps the same geometry, materials, cameras and render targets throughout the streaming edits.
struct Scene {
    app: App,
    views: Vec<(View, Entity, Handle<Image>)>,
    regions: [Entity; 2],
}

impl Scene {
    /// Builds one headless renderer containing a red pane at depth 1, a blue pane at 4 and a white wall at 7.
    fn new() -> Self {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../assets"
                    )
                    .into(),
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
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>(),
        )
        .add_plugins(VoxelRenderPlugin);
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.plugins_state() == PluginsState::Adding {
            assert!(Instant::now() < deadline, "renderer startup timed out");
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        let regions = [Self::water(1.0, -2.0), Self::water(-5.0, -12.0)]
            .map(|region| world.spawn(region).id());

        let wall = world.resource_mut::<Assets<StandardMaterial>>().add(
            StandardMaterial {
                unlit: true,
                ..default()
            },
        );
        // The wall and water extend beyond the off-axis reference ray for every projection.
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(20.0, 20.0, 1.0));
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(wall),
            Transform::from_xyz(0.0, 0.0, -7.5),
        ));

        let image = Image::new(
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            },
            TextureDimension::D2,
            vec![255, 0, 0, 160, 0, 0, 255, 192],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        let array = world.resource_mut::<Assets<Image>>().add(image);
        let animations = world.resource_mut::<Assets<ShaderBuffer>>().add(
            ShaderBuffer::new(vec![[1_u32, 1]; 2], RenderAssetUsages::all()),
        );
        world.insert_resource(BlockTextures { array, animations });
        world.run_schedule(OnEnter(GameState::InGame));
        let glass = world.resource::<VoxelMaterials>().translucent.clone();
        // The offset rear pane overlaps the front pane only on the right sample in both projections.
        for (layer, width, x, z) in
            [(0.0, 0.4, 0.0, -1.0), (1.0, 0.54, 0.32, -4.0)]
        {
            let mut mesh = Mesh::from(Rectangle::new(width, 0.4));
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[layer, 1.0]; 4]);
            // Zero vertex alpha disables lighting while the texture controls transparency.
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![[1.0, 1.0, 1.0, 0.0]; 4],
            );
            let pane = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world.spawn((
                Mesh3d(pane),
                MeshMaterial3d(glass.clone()),
                Transform::from_xyz(x, 0.0, z),
            ));
        }

        let views = [
            View::Dry,
            View::Perspective(Msaa::Off, 0.1),
            View::Perspective(Msaa::Sample4, 0.8),
            View::Orthographic(Msaa::Off, 0.0),
            View::Orthographic(Msaa::Sample4, 0.8),
        ]
        .into_iter()
        .map(|case| case.spawn(world))
        .collect();
        Self {
            app,
            regions,
            views,
        }
    }

    /// Covers the visible wall with one water interval along the negative z axis.
    fn water(front: f32, back: f32) -> WaterRegion {
        WaterRegion::from(vec![Aabb {
            min: Vec3::new(-10.0, -10.0, back),
            max: Vec3::new(10.0, 10.0, front),
        }])
    }

    /// Streams a new set of world-space bounds into an existing region entity.
    fn replace(&mut self, region: Entity, front: f32, back: f32) {
        self.app
            .world_mut()
            .entity_mut(region)
            .insert(Self::water(front, back));
    }

    /// Changes camera immersion independently of mesh and texture lifetimes.
    fn submerge(&mut self, enabled: bool) {
        for (view, camera, _) in &self.views {
            self.app
                .world_mut()
                .get_mut::<CameraEnvironment>(*camera)
                .expect("fixture camera has an environment")
                .underwater = enabled && !matches!(view, View::Dry);
        }
    }

    /// Waits for GPU readiness and checks the opaque and layered glass pixels from every view.
    fn capture(&mut self, stage: &str, paths: [f32; 3]) {
        let deadline = Instant::now() + Duration::from_secs(60);
        let shader = self
            .app
            .world()
            .resource::<AssetServer>()
            .load::<Shader>("shaders/water_volume.wesl");
        let mut ready_frames = 0;
        while ready_frames < 3 {
            assert!(
                Instant::now() < deadline,
                "{stage}: water pipeline preparation timed out"
            );
            self.app.update();
            let ready = self
                .app
                .world()
                .resource::<AssetServer>()
                .is_loaded_with_dependencies(shader.id())
                && self
                    .app
                    .sub_app(RenderApp)
                    .world()
                    .resource::<PipelineCache>()
                    .waiting_pipelines()
                    .next()
                    .is_none();
            ready_frames = if ready { ready_frames + 1 } else { 0 };
        }
        let (send, received) = mpsc::channel();
        for (view, _, target) in &self.views {
            let send = send.clone();
            let view = *view;
            self.app
                .world_mut()
                .spawn(Screenshot::image(target.clone()))
                .observe(move |shot: On<'_, '_, ScreenshotCaptured>| {
                    let pixel = |x| {
                        shot.image
                            .get_color_at(x, View::CENTER)
                            .expect("reference pixel is inside the screenshot")
                            .to_linear()
                            .to_vec3()
                    };
                    send.send((view, View::SAMPLE_X.map(pixel)))
                        .expect("readback receiver outlives all captures");
                });
        }
        let mut remaining = self.views.len();
        while remaining > 0 {
            assert!(
                Instant::now() < deadline,
                "{stage}: water readback timed out"
            );
            self.app.update();
            for (view, samples) in received.try_iter() {
                view.check(samples, paths, stage);
                remaining -= 1;
            }
        }
    }
}

/// Streaming behind glass changes only the light coming through it; dry edits apply on re-entry.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn blends_only_water_in_front_of_visible_geometry() {
    let mut scene = Scene::new();
    let [near, far] = scene.regions;
    // The expected path lengths end at the front pane (1), rear pane (4), and wall (7).
    // At first the two disjoint intervals cover [0,2] and [5,12], with the latter clipped by the wall.
    scene.capture("two intervals", [1.0, 2.0, 4.0]);

    scene
        .app
        .world_mut()
        .entity_mut(far)
        .remove::<WaterRegion>();
    scene.capture("removed rear water", [1.0, 2.0, 2.0]);
    scene.replace(far, -3.0, -6.5);
    scene.capture("replaced rear water", [1.0, 3.0, 5.5]);

    // Adjust both regions over distinct dry frames, including two revisions of the near region.
    scene.submerge(false);
    scene.replace(near, 1.0, -0.25);
    scene.app.update();
    scene.replace(far, -3.0, -6.0);
    scene.app.update();
    scene.replace(near, 1.0, -0.5);
    scene.capture("dry during streaming", [0.0; 3]);
    scene.submerge(true);
    scene.capture("re-entered edited water", [0.5, 1.5, 3.5]);
}
