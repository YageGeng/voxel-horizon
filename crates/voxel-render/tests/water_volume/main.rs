//! Offscreen readback of opaque walls and production voxel glass through streamed water.

mod above;
mod ambient;
mod biomes;
mod classic;
mod colored;
mod exposure;
mod fog;
mod geometry;
mod held;
mod mining;
mod motion;
mod occlusion;
mod optics;
mod pages;
mod plants;
mod sampling;
mod scale;
mod shafts;
mod sky_light;
mod soft_shadows;
mod switching;
mod throughput;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use bevy::app::PluginsState;
use bevy::asset::RenderAssetUsages;
use bevy::camera::{Exposure, RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
use bevy::pbr::ScreenSpaceTransmission;
use bevy::prelude::*;
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::render_resource::{
    Extent3d, PipelineCache, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::settings::WgpuSettings;
use bevy::render::storage::ShaderBuffer;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{RenderApp, RenderPlugin};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use voxel_assets::{
    BlockTextures, TextureArray, TextureArrayBuilder, TexturePages,
};
use voxel_block::{Aabb, EmissionMeta, McMeta, ResourceLocation};
use voxel_core::GameState;
use voxel_mesh::{LightLevels, MeshBuffers, PackedVertex, WaterVolume};
use voxel_render::{
    CameraEnvironment, Daylight, FogBuffer, MeshBuffersExt, SkyLight,
    TerrainFog, VoxelFeatures, VoxelMaterial, VoxelMaterials,
    VoxelRenderPlugin, WaterFeatures, WaterOptions, WaterRegion,
};

/// Palette index of the fixture's unshaded white paint; index zero is shaded white.
const UNSHADED: u16 = 1;

/// Texture layer, after the two panes and the ten crack stages, of white that glows.
const GLOW: u16 = 12;
/// Texture layer of dark grey declared with [`EMISSION`] but below its threshold.
const DIM: u16 = 13;
/// Texture layer of white without emission.
const PLAIN: u16 = 14;
/// Texture layer of white at alpha 96: neutral translucent water.
const CLEAR: u16 = 15;
/// Non-emissive 18% linear grey for measuring multiplicative lighting in LDR.
const GREY: u16 = 16;
/// Emission declared on [`GLOW`] and [`DIM`].
const EMISSION: EmissionMeta = EmissionMeta {
    strength: 2.0,
    threshold: 0.5,
};

/// Packed quad in the XY plane facing +Z with Bevy's `Rectangle` corners and UVs; every
/// corner copies `vertex`'s layer, light and paint.
fn packed_rectangle(width: f32, height: f32, vertex: PackedVertex) -> Mesh {
    tiled_rectangle(width, height, Vec2::ONE, vertex)
}

/// Extends UVs across a single quad just as the greedy mesher does.
fn tiled_rectangle(
    width: f32,
    height: f32,
    tiles: Vec2,
    mut vertex: PackedVertex,
) -> Mesh {
    let (x, y) = (width / 2.0, height / 2.0);
    vertex.face = PackedVertex::face_code(Vec3::Z);
    let mut buffers = MeshBuffers::builder()
        .indices(vec![0, 1, 2, 0, 2, 3])
        .build();
    for (position, uv) in [
        ([x, y], [1., 0.]),
        ([-x, y], [0., 0.]),
        ([-x, -y], [0., 1.]),
        ([x, -y], [1., 1.]),
    ] {
        vertex.position = Vec2::from_array(position).extend(0.);
        vertex.uv = Vec2::from_array(uv) * tiles;
        buffers.push(vertex);
    }
    buffers.into_mesh(RenderAssetUsages::all())
}

/// Light word of an open-AO vertex with the given sky deficit and block light nibbles.
fn light(levels: u16) -> u16 {
    levels << 2 | 3
}

/// Incident illumination used for the analytical pixel reference.
#[derive(Clone, Copy)]
enum PoolLight {
    Daylight,
    Dark,
    RearLamp,
    Striped,
}

/// Every camera sees the same two colored panes and white wall at the same time.
#[derive(Clone, Copy, Debug)]
enum View {
    Dry,
    Perspective(Msaa, f32),
    Orthographic(Msaa, f32),
    BehindEye(Msaa),
}

impl View {
    const SIZE: u32 = 65;
    const CENTER: u32 = Self::SIZE / 2;
    // Left sees only the wall, center sees the red pane, and right sees both panes.
    const SAMPLE_X: [u32; 3] =
        [Self::CENTER - 21, Self::CENTER, Self::CENTER + 7];
    const FOV: f32 = std::f32::consts::FRAC_PI_4;

    /// Creates a separate readback target per view to exercise the shared material's camera state.
    fn spawn(
        self,
        world: &mut World,
        extent: UVec2,
    ) -> (Self, Entity, Handle<Image>) {
        let mut image = Image::new_target_texture(
            extent.x,
            extent.y,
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
            Self::Orthographic(msaa, _) | Self::BehindEye(msaa) => (
                msaa,
                Projection::Orthographic(OrthographicProjection {
                    near: if let Self::Orthographic(_, near) = self {
                        near
                    } else {
                        -80.0
                    },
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
                CameraEnvironment::builder().underwater(underwater).build(),
                msaa,
                // The production camera's exposure, at which custom light keeps its tuned level.
                Exposure {
                    ev100: voxel_render::EyeAdaptation::BASE_EV,
                },
                Tonemapping::None,
                DebandDither::Disabled,
                RenderTarget::Image(target.clone().into()),
                Transform::from_xyz(
                    0.0,
                    0.0,
                    match self {
                        Self::Dry => 1.01,
                        Self::BehindEye(_) => -72.,
                        _ => 0.,
                    },
                ),
            ))
            .id();
        (self, entity, target)
    }

    /// Compares linear RGB with back-to-front alpha composition along each of the three sightlines.
    fn check(
        self,
        samples: [Vec3; 3],
        paths: [f32; 3],
        panes_rgb: [Vec3; 2],
        stage: &str,
        lighting: PoolLight,
    ) {
        let [near, far, wall] =
            if matches!(self, Self::Dry | Self::BehindEye(_)) {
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
                let water = Vec3::new(0.01002, 0.14732, 0.22341);
                let trans = |distance: f32| (-0.075 * distance * scale).exp();
                match lighting {
                    PoolLight::Dark => color * trans(path),
                    PoolLight::RearLamp => {
                        // Two dark blocks precede the illuminated water along the camera ray.
                        let far = (path - 2.0).max(0.0);
                        (water * Vec3::new(1.0, 0.73, 0.40))
                            .lerp(color, trans(far))
                            * trans(path.min(2.0))
                    },
                    PoolLight::Striped => {
                        // Integrate the known, separated slabs back to front as a pixel reference.
                        let mut result = color;
                        for i in (0..64).rev() {
                            let entry = i as f32;
                            let wet = (path - entry).clamp(0.0, 0.75);
                            let source = if (i / 8) % 2 == 0 {
                                water
                            } else {
                                Vec3::ZERO
                            };
                            result = source.lerp(result, trans(wet));
                        }
                        result
                    },
                    PoolLight::Daylight => water.lerp(color, trans(path)),
                }
            };
            let wall_color = if !matches!(lighting, PoolLight::Daylight) {
                Vec3::ZERO
            } else {
                Vec3::ONE
            };
            let mut expected = attenuate(wall_color, wall);
            if panes == 2 {
                expected =
                    expected.lerp(attenuate(panes_rgb[1], far), 192.0 / 255.0);
            }
            if panes >= 1 {
                expected =
                    expected.lerp(attenuate(panes_rgb[0], near), 160.0 / 255.0);
            }
            assert!(
                sample.abs_diff_eq(expected, 0.012),
                "{stage} {self:?} pixel {x} through {panes} panes: {sample}, expected {expected}"
            );
        }
    }
}

/// Keeps the same geometry, materials, cameras and render targets throughout the streaming edits.
#[derive(typed_builder::TypedBuilder)]
struct Scene {
    app: App,
    views: Vec<(View, Entity, Handle<Image>)>,
    regions: [Entity; 2],
    /// Glass panes as (mesh, width, texture layer), rebuilt when their baked light changes.
    panes: Vec<(Handle<Mesh>, f32, u16)>,
}

impl Scene {
    /// Builds one headless renderer containing a red pane at depth 1, a blue pane at 4 and a white wall at 7.
    fn new(cameras: &[View], extent: UVec2) -> Self {
        Self::with_array(cameras, extent, default(), |_| {
            (Self::fixture_array(), u32::MAX)
        })
    }

    /// Assemble the standard water, crack and emission layers for the existing scenes.
    fn fixture_array() -> TextureArray {
        let id =
            |name: &str| name.parse::<ResourceLocation>().expect("valid id");
        let cracks: [_; 10] = std::array::from_fn(|stage| {
            let name = format!("block/destroy_stage_{stage}");
            let png = std::fs::read(format!(
                "{}/../../assets/content/assets/horizon/textures/{name}.png",
                env!("CARGO_MANIFEST_DIR")
            ))
            .expect("crack stage file");
            let image = Image::from_buffer(
                &png,
                ImageType::Extension("png"),
                CompressedImageFormats::NONE,
                true,
                ImageSampler::Default,
                RenderAssetUsages::all(),
            )
            .expect("crack stage png");
            (id(&name), image)
        });

        // Match the generated pack's resolution and keep the two glass panes in layers 0 and 1.
        let cracks_size = cracks[0].1.texture_descriptor.size;
        let mut builder = TextureArrayBuilder::default();
        for (name, rgba) in
            [("red", [255, 0, 0, 160]), ("blue", [0, 0, 255, 192])]
        {
            let fill = Image::new_fill(
                cracks[0].1.texture_descriptor.size,
                TextureDimension::D2,
                &rgba,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::all(),
            );
            builder
                .push(&id(&format!("block/{name}")), &fill, None)
                .expect("pane layer");
        }
        for (name, image) in cracks {
            builder.push(&name, &image, None).expect("crack layer");
        }
        let glowing = McMeta::builder().emission(EMISSION).build();
        for (name, value, alpha, meta) in [
            ("glow", 255, 255, Some(&glowing)),
            ("dim", 51, 255, Some(&glowing)),
            ("plain", 255, 255, None),
            ("clear", 255, 96, None),
            ("grey", 118, 255, None),
        ] {
            let fill = Image::new_fill(
                cracks_size,
                TextureDimension::D2,
                &[value, value, value, alpha],
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::all(),
            );
            builder
                .push(&id(&format!("block/{name}")), &fill, meta)
                .expect("emission layer");
        }
        let built = builder.finish();
        assert_eq!(
            built.table.get(&id("block/glow")).map(|t| t.base_layer),
            Some(GLOW)
        );
        built
    }

    /// Select a logical pack and physical capacity after discovering the actual render device.
    fn with_array(
        cameras: &[View],
        extent: UVec2,
        settings: WgpuSettings,
        build: impl FnOnce(&World) -> (TextureArray, u32),
    ) -> Self {
        // Most fixtures measure a settled image. Keep the live-switch test on
        // the game's asynchronous renderer without changing other readbacks.
        Self::with_renderer(
            cameras,
            extent,
            RenderPlugin {
                render_creation: settings.into(),
                synchronous_pipeline_compilation: true,
                ..default()
            },
            build,
        )
    }

    /// Build a windowless scene with the requested device and compilation mode.
    fn with_renderer(
        cameras: &[View],
        extent: UVec2,
        renderer: RenderPlugin,
        build: impl FnOnce(&World) -> (TextureArray, u32),
    ) -> Self {
        let mut app = App::new();
        // Bevy's tracing subscriber is process-wide, including when both ignored tests run together.
        static LOGGING: std::sync::Once = std::sync::Once::new();
        LOGGING.call_once(|| {
            app.add_plugins(bevy::log::LogPlugin::default());
        });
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
                .set(renderer)
                .disable::<bevy::log::LogPlugin>()
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>(),
        )
        .add_plugins((
            VoxelRenderPlugin,
            bevy::render::diagnostic::RenderDiagnosticsPlugin,
        ));
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.plugins_state() == PluginsState::Adding {
            assert!(Instant::now() < deadline, "renderer startup timed out");
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        // Standalone weather tests publish forecasts without the gameplay scene.
        world.init_resource::<voxel_render::ForecastCache>();
        // The analytical reference illuminates the panes with voxel skylight and lamps alone.
        world.insert_resource(GlobalAmbientLight::NONE);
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

        // The production split and material setup must run before either page is uploaded.
        let (built, capacity) = build(world);
        let limits = world
            .resource::<bevy::render::renderer::RenderDevice>()
            .limits();
        let pages = TexturePages::split(
            built.image,
            capacity.min(limits.max_texture_array_layers),
            limits.max_texture_dimension_2d,
        )
        .expect("fixture texture pages fit the adapter");
        let emission = world
            .resource_mut::<Assets<ShaderBuffer>>()
            .add(ShaderBuffer::new(built.emissions, RenderAssetUsages::all()));
        let mut images = world.resource_mut::<Assets<Image>>();
        let array = images.add(pages.first);
        let extra = pages.rest.map(|image| images.add(image));
        let animations = world.resource_mut::<Assets<ShaderBuffer>>().add(
            ShaderBuffer::new(built.animations, RenderAssetUsages::all()),
        );
        // Shaded white at index zero and unshaded white at `UNSHADED`, as a registry would bake them.
        let paints = world.resource_mut::<Assets<ShaderBuffer>>().add(
            ShaderBuffer::new(
                // A third unshaded paint exercises biome lookup without sunlight changing the reference.
                vec![
                    0x01FF_FFFF_u32,
                    0x00FF_FFFF,
                    voxel_block::Paint {
                        tint: [255; 3],
                        biome: Some(voxel_block::BiomeTint::Grass),
                        shade: false,
                    }
                    .packed(),
                    // Distinguish a real turf top from plain grass and preserve
                    // a species swatch when testing the 11% foliage contribution.
                    voxel_block::Paint {
                        tint: [255; 3],
                        biome: Some(voxel_block::BiomeTint::Turf),
                        shade: false,
                    }
                    .packed(),
                    voxel_block::Paint {
                        tint: [99, 157, 57],
                        biome: Some(voxel_block::BiomeTint::Foliage),
                        shade: false,
                    }
                    .packed(),
                ],
                RenderAssetUsages::all(),
            ),
        );
        world.insert_resource(
            BlockTextures::builder()
                // Any 2D array satisfies the flowing-water binding of blended materials.
                .fluid_array(array.clone())
                .fluid_animations(animations.clone())
                .array(array)
                .extra_array(extra)
                .animations(animations)
                .emission(emission)
                .paints(paints)
                .table(built.table)
                .build(),
        );
        world.run_schedule(OnEnter(GameState::InGame));
        // Nor do caves keep their dim floor light, which tests of it turn on.
        let sky = world.resource::<SkyLight>().clone();
        sky.set(
            &mut world.resource_mut::<Assets<ShaderBuffer>>(),
            &Daylight::default(),
            None,
            0.,
        );
        let glass = world.resource::<VoxelMaterials>().translucent.clone();
        // The offset rear pane overlaps the front pane only on the right sample in both projections.
        let mut panes = Vec::new();
        for (layer, width, x, z) in [(0, 0.4, 0.0, -1.0), (1, 0.54, 0.32, -4.0)]
        {
            // The unshaded paint disables lighting while the texture controls transparency.
            let mesh = packed_rectangle(
                width,
                0.4,
                PackedVertex::builder()
                    .layer(layer)
                    .light(light(0))
                    .paint(UNSHADED)
                    .build(),
            );
            let pane = world.resource_mut::<Assets<Mesh>>().add(mesh);
            panes.push((pane.clone(), width, layer));
            world.spawn((
                Mesh3d(pane),
                MeshMaterial3d(glass.clone()),
                Transform::from_xyz(x, 0.0, z),
            ));
        }

        let views = cameras
            .iter()
            .map(|view| view.spawn(world, extent))
            .collect();
        Self::builder()
            .app(app)
            .views(views)
            .regions(regions)
            .panes(panes)
            .build()
    }

    /// Rebuilds every pane with the light nibbles chosen for its texture layer.
    fn relight(&mut self, levels: impl Fn(u16) -> u16) {
        let mut meshes = self.app.world_mut().resource_mut::<Assets<Mesh>>();
        for &(ref handle, width, layer) in &self.panes {
            let mesh = packed_rectangle(
                width,
                0.4,
                PackedVertex::builder()
                    .layer(layer)
                    .light(light(levels(layer)))
                    .paint(UNSHADED)
                    .build(),
            );
            meshes
                .insert(handle, mesh)
                .expect("pane handle stays valid");
        }
    }

    /// Covers the visible wall with one water interval along the negative z axis.
    fn water(front: f32, back: f32) -> WaterRegion {
        WaterRegion::from(vec![Aabb {
            min: Vec3::new(-10.0, -10.0, back),
            max: Vec3::new(10.0, 10.0, front),
        }])
    }

    /// Compares all 64 disjoint slabs against the analytical integral for both signs of the view ray.
    fn check_striped_pool(&mut self) {
        let [near, far] = self.regions;
        let world = self.app.world_mut();
        world.entity_mut(near).remove::<WaterRegion>();
        for mut wall in world.query_filtered::<&mut Transform, With<MeshMaterial3d<StandardMaterial>>>().iter_mut(world) {
            wall.translation.z = -64.5;
            wall.scale.x = 8.;
        }
        // Rotate the entire fixture after each readback to reverse and then restore its view direction.
        for reversed in [false, true] {
            let stripes: Vec<_> = (0..64)
                .rev()
                .map(|i| {
                    let entry = i as f32;
                    let (min, max) = if reversed {
                        (entry, entry + 0.75)
                    } else {
                        (-entry - 0.75, -entry)
                    };
                    WaterVolume {
                        bounds: Aabb {
                            min: Vec3::new(-100., -100., min),
                            max: Vec3::new(100., 100., max),
                        },
                        light: LightLevels::new(
                            if (i / 8) % 2 == 0 { 15 } else { 0 },
                            0,
                        ),
                    }
                })
                .collect();
            self.app
                .world_mut()
                .entity_mut(far)
                .insert(WaterRegion::from(stripes));
            self.capture(
                if reversed {
                    "interleaved +Z"
                } else {
                    "interleaved -Z"
                },
                [1., 4., 64.],
                [Vec3::ZERO; 2],
                PoolLight::Striped,
            );
            let world = self.app.world_mut();
            let mut objects = world.query_filtered::<&mut Transform, Or<(With<Camera3d>, With<Mesh3d>)>>();
            for mut transform in objects.iter_mut(world) {
                transform
                    .rotate_around(Vec3::ZERO, Quat::from_xyzw(0., 1., 0., 0.));
            }
            // Retained transparent draw items keep their initial sorting centers. Each
            // mirrored fixture gets stationary panes at its new world-space positions.
            let mut panes = world.query::<(
                Entity,
                &Mesh3d,
                &MeshMaterial3d<voxel_render::VoxelMaterial>,
                &Transform,
            )>();
            let panes: Vec<_> = panes
                .iter(world)
                .map(|(id, mesh, material, transform)| {
                    (id, (mesh.clone(), material.clone(), *transform))
                })
                .collect();
            for (id, pane) in panes {
                world.despawn(id);
                world.spawn(pane);
            }
        }
    }

    /// Removes the fixture's meshes, leaving the views, the sun and the water regions.
    fn clear_fixture(&mut self) {
        let world = self.app.world_mut();
        let meshes: Vec<_> = world
            .query_filtered::<Entity, With<Mesh3d>>()
            .iter(world)
            .collect();
        for entity in meshes {
            world.despawn(entity);
        }
    }

    /// Turns every sun's shadow map on or off.
    fn cast_shadows(&mut self, on: bool) {
        let world = self.app.world_mut();
        for mut sun in world.query::<&mut DirectionalLight>().iter_mut(world) {
            sun.shadow_maps_enabled = on;
        }
    }

    /// Points every sun so its light travels along `travel`, with `up` as its up axis.
    fn aim_sun(&mut self, travel: Vec3, up: Vec3) {
        let world = self.app.world_mut();
        let suns: Vec<_> = world
            .query_filtered::<Entity, With<DirectionalLight>>()
            .iter(world)
            .collect();
        for sun in suns {
            world
                .entity_mut(sun)
                .insert(Transform::default().looking_to(travel, up));
        }
    }

    /// Writes `fog` into the shared fog buffer; the fixture has no fog settings that would
    /// compose another one over it.
    fn write_fog(&mut self, fog: TerrainFog) {
        let world = self.app.world_mut();
        let buffer = world.resource::<FogBuffer>().clone();
        buffer.set(&mut world.resource_mut::<Assets<ShaderBuffer>>(), fog);
    }

    /// Linear RGB of pixel `(x, y)` in the first view, once the frame settles.
    fn pixel(&mut self, label: &str, x: u32, y: u32) -> Vec3 {
        let mut color = Vec3::ZERO;
        self.readback(label, |_, image| {
            color = image
                .get_color_at(x, y)
                .expect("sample pixel")
                .to_linear()
                .to_vec3();
        });
        color
    }

    /// Streams a new set of world-space bounds into an existing region entity.
    fn replace(&mut self, region: Entity, front: f32, back: f32) {
        self.app
            .world_mut()
            .entity_mut(region)
            .insert(Self::water(front, back));
    }

    /// Gives every view the scene color copy water optics read, or takes it away, and
    /// compiles `features` into the voxel materials.
    fn water_optics(&mut self, on: bool, features: WaterFeatures) {
        let world = self.app.world_mut();
        for (_, camera, _) in &self.views {
            let mut entity = world.entity_mut(*camera);
            if on {
                entity.insert(ScreenSpaceTransmission {
                    steps: WaterOptions::COPY_STEPS,
                    ..default()
                });
            } else {
                entity.remove::<ScreenSpaceTransmission>();
            }
        }
        world.resource_scope(
            |world, mut assets: Mut<'_, Assets<VoxelMaterial>>| {
                let materials = world.resource::<VoxelMaterials>();
                let current = assets
                    .get(&materials.solid)
                    .expect("solid material")
                    .extension
                    .features;
                materials.set_features(
                    &mut assets,
                    VoxelFeatures {
                        water: features,
                        ..current
                    },
                );
            },
        );
    }

    /// Recompiles the terrain material with `edit` applied to its features.
    fn compile(&mut self, edit: impl FnOnce(&mut VoxelFeatures)) {
        let world = self.app.world_mut();
        let solid = world.resource::<VoxelMaterials>().solid.clone();
        let mut assets = world.resource_mut::<Assets<VoxelMaterial>>();
        if let Some(mut material) = assets.get_mut(&solid) {
            edit(&mut material.extension.features);
        }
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
    fn capture(
        &mut self,
        stage: &str,
        paths: [f32; 3],
        panes_rgb: [Vec3; 2],
        lighting: PoolLight,
    ) {
        self.readback(stage, |view, image| {
            let samples = View::SAMPLE_X.map(|x| {
                image
                    .get_color_at(x, View::CENTER)
                    .expect("reference pixel")
                    .to_linear()
                    .to_vec3()
            });
            view.check(samples, paths, panes_rgb, stage, lighting);
        });
    }

    /// Reads settled, resolved color from every camera through the production render graph.
    fn readback(&mut self, stage: &str, mut check: impl FnMut(View, &Image)) {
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
                    send.send((view, shot.image.clone()))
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
            for (view, image) in received.try_iter() {
                check(view, &image);
                remaining -= 1;
            }
        }
    }
}

/// Streaming behind glass changes only the light coming through it; dry edits apply on re-entry.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn blends_only_water_in_front_of_visible_geometry() {
    blends_only_water(false);
}

/// The same with the scene color copy water optics read: glass and water drawn in the
/// transmissive phase stay inside the underwater switch's bracket.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn blends_only_water_in_front_of_visible_geometry_with_optics() {
    blends_only_water(true);
}

/// Streams water behind glass, with water optics when `optics`, and checks every view.
fn blends_only_water(optics: bool) {
    let mut scene = Scene::new(
        &[
            View::Dry,
            View::Perspective(Msaa::Off, 0.1),
            View::Perspective(Msaa::Sample4, 0.8),
            View::Orthographic(Msaa::Off, 0.0),
            View::Orthographic(Msaa::Sample4, 0.8),
            // These cameras see both panes and the wall behind their eye plane.
            View::BehindEye(Msaa::Off),
            View::BehindEye(Msaa::Sample4),
        ],
        UVec2::splat(View::SIZE),
    );
    scene.water_optics(optics, WaterFeatures::default());
    // The references light the panes with full daylight: without a shadow map the front
    // pane does not shade the one behind it, as the sun shining along the view would.
    scene.cast_shadows(false);
    let [near, far] = scene.regions;
    let daylight = [Vec3::X, Vec3::Z];
    // The expected path lengths end at the front pane (1), rear pane (4), and wall (7).
    // At first the two disjoint intervals cover [0,2] and [5,12], with the latter clipped by the wall.
    scene.capture(
        "two intervals",
        [1.0, 2.0, 4.0],
        daylight,
        PoolLight::Daylight,
    );

    scene
        .app
        .world_mut()
        .entity_mut(far)
        .remove::<WaterRegion>();
    scene.capture(
        "removed rear water",
        [1.0, 2.0, 2.0],
        daylight,
        PoolLight::Daylight,
    );
    scene.replace(far, -3.0, -6.5);
    scene.capture(
        "replaced rear water",
        [1.0, 3.0, 5.5],
        daylight,
        PoolLight::Daylight,
    );

    // Adjust both regions over distinct dry frames, including two revisions of the near region.
    scene.submerge(false);
    scene.replace(near, 1.0, -0.25);
    scene.app.update();
    scene.replace(far, -3.0, -6.0);
    scene.app.update();
    scene.replace(near, 1.0, -0.5);
    scene.capture(
        "dry during streaming",
        [0.0; 3],
        daylight,
        PoolLight::Daylight,
    );
    scene.submerge(true);
    scene.capture(
        "re-entered edited water",
        [0.5, 1.5, 3.5],
        daylight,
        PoolLight::Daylight,
    );
    // Red receives sky 9 and lamp 6, while blue sees only a level-15 lamp.
    // The same material must apply these channels before the camera's water attenuation.
    // Red, unshaded at sky s = 0.6 without a shadow map: daylight 1 takes the ambient share
    // 0.45 · smoothstep(s) = 0.2916 and the sun's 0.55 · s⁸ = 0.0092; its lamp 0.4² = 0.16
    // dims by 1 − 0.5 · s² under the noon sky to 0.1312, 0.4320 in all. Blue, at sky 0, keeps
    // the warm lamp's blue 0.40 undimmed, and the fixture has no cave light.
    scene.relight(|layer| if layer == 0 { 0x66 } else { 0xFF });
    scene.capture(
        "independent sky and lamp light",
        [0.5, 1.5, 3.5],
        [Vec3::X * 0.4320, Vec3::Z * 0.40],
        PoolLight::Daylight,
    );
    // Remove all incident light, then illuminate just the far half with a lamp.
    for (_, mat) in scene
        .app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .iter_mut()
    {
        mat.base_color = Color::BLACK;
    }
    scene.relight(|_| 0xF0);
    let segment = |front, back, lamp| WaterVolume {
        bounds: Aabb {
            min: Vec3::new(-10., -10., back),
            max: Vec3::new(10., 10., front),
        },
        light: LightLevels::new(0, lamp),
    };
    scene
        .app
        .world_mut()
        .entity_mut(near)
        .insert(WaterRegion::from(vec![segment(1., -2., 0)]));
    scene
        .app
        .world_mut()
        .entity_mut(far)
        .insert(WaterRegion::from(vec![segment(-2., -10., 0)]));
    scene.capture("unlit pool", [1., 4., 7.], [Vec3::ZERO; 2], PoolLight::Dark);
    // Multiple adjacent lamp-lit leaves must agree with a single contiguous lit interval.
    let volumes: Vec<_> = (0..24)
        .map(|i| {
            let front = -2. - i as f32 * 0.25;
            segment(front, front - 0.25, 15)
        })
        .collect();
    scene
        .app
        .world_mut()
        .entity_mut(far)
        .insert(WaterRegion::from(volumes));
    scene.capture(
        "lamp behind dark water",
        [1., 4., 7.],
        [Vec3::ZERO; 2],
        PoolLight::RearLamp,
    );
    scene.check_striped_pool();
    scene
        .app
        .world_mut()
        .entity_mut(near)
        .insert(WaterRegion::from(vec![segment(1., -2., 0)]));
    scene
        .app
        .world_mut()
        .entity_mut(far)
        .insert(WaterRegion::from(vec![segment(-2., -8., 15)]));
    // A clear-depth pixel terminates at the last water exit, including with an orthographic near plane of zero.
    let world = scene.app.world_mut();
    world.insert_resource(ClearColor(Color::BLACK));
    let walls = world
        .query_filtered::<Entity, With<MeshMaterial3d<StandardMaterial>>>()
        .iter(world)
        .collect::<Vec<_>>();
    for entity in walls {
        world.despawn(entity);
    }
    scene.capture(
        "lamp against clear depth",
        [1., 4., 8.],
        [Vec3::ZERO; 2],
        PoolLight::RearLamp,
    );
}

/// Subpixel fence-post coverage clips the water path independently of the glass in front.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn resolves_fence_glass_and_waterline_edges() {
    let mut scene = Scene::new(
        &[View::Orthographic(Msaa::Sample4, 0.1)],
        UVec2::splat(View::SIZE),
    );
    let [pool, other] = scene.regions;
    let world = scene.app.world_mut();
    world.entity_mut(other).remove::<WaterRegion>();
    // The water surface crosses the center row, while the post's left edge bisects the center column.
    world.entity_mut(pool).insert(WaterRegion::from(vec![Aabb {
        min: Vec3::new(-10., -10., -8.),
        max: Vec3::new(10., 0., 1.),
    }]));
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(0.25, 1., 0.25));
    let white = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            unlit: true,
            ..default()
        },
    );
    world.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(white),
        Transform::from_xyz(0.125, 0., -2.125),
    ));
    scene.readback("silhouettes", |_, image| {
        let c = View::CENTER;
        let pixel = |x, y| {
            image
                .get_color_at(x, y)
                .expect("edge pixel")
                .to_linear()
                .to_vec3()
        };
        // A dry white post and a dry white wall have different wet distances but equal dry color.
        // At y=c+6 the red pane also covers all three pixels, at y=c+16 neither pane covers them.
        for y in [c + 6, c + 16] {
            let left = pixel(c - 1, y);
            let right = pixel(c + 1, y);
            let edge = pixel(c, y);
            assert!(
                left.distance(right) > 0.12,
                "missing wet post or glass at {y}: {left} {right}"
            );
            assert!(
                edge.abs_diff_eq((left + right) * 0.5, 0.016),
                "post edge at {y}: {left} {edge} {right}"
            );
        }
        // Evaluate the waterline away from both panes and the post.
        let x = c - 23;
        let [dry, edge, wet] = [c - 1, c, c + 1].map(|y| pixel(x, y));
        assert!(dry.distance(wet) > 0.25, "missing waterline: {dry} {wet}");
        assert!(
            edge.abs_diff_eq((dry + wet) * 0.5, 0.016),
            "waterline: {dry} {edge} {wet}"
        );
    });
}

/// Two instances of a shared item mesh must read their own sky and lamp levels after a lighting edit.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn shared_item_instances_use_independent_voxel_light() {
    use bevy::mesh::MeshTag;
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let world = scene.app.world_mut();
    let material = world.resource::<VoxelMaterials>().solid.clone();
    // The item-light flag selects the per-instance mesh tag, as dropped item models do.
    let quad = packed_rectangle(
        0.27,
        0.4,
        PackedVertex::builder()
            .item_light(true)
            .paint(UNSHADED)
            .build(),
    );
    let mesh = world.resource_mut::<Assets<Mesh>>().add(quad);
    let [left, right] = [(-0.14, 0u32), (0.14, 0xf0)].map(|(x, tag)| {
        world
            .spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                MeshTag::new(tag),
                Transform::from_xyz(x, 0., 0.3),
            ))
            .id()
    });
    for (label, expected) in [
        ("daylight and sealed cave", [1., 0.]),
        ("lamp and daylight", [64. / 225., 1.]),
    ] {
        scene.readback(label, |_, image| {
            for (x, level) in [18, 46].into_iter().zip(expected) {
                let red = image
                    .get_color_at(x, View::CENTER)
                    .unwrap()
                    .to_linear()
                    .red;
                assert!(
                    (red - level).abs() < 0.045,
                    "{label} at {x}: expected {level}, read {red}"
                );
            }
        });
        let world = scene.app.world_mut();
        world.entity_mut(left).insert(MeshTag::new(0xf8));
        world.entity_mut(right).insert(MeshTag::new(0));
    }
}
