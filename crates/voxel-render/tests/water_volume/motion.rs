//! Motion vectors under temporal anti-aliasing: terrain and items draw their own motion in the
//! prepass, and the sky is reprojected from depth.

use std::sync::mpsc;

use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::camera::CameraProjection;
use bevy::core_pipeline::core_3d::main_transparent_pass_3d;
use bevy::core_pipeline::prepass::{
    NoBackgroundMotionVectors, ViewPrepassTextures,
};
use bevy::core_pipeline::schedule::Core3d;
use bevy::core_pipeline::{Core3dSystems, FullscreenShader};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
    Buffer, BufferDescriptor, BufferUsages, CachedRenderPipelineId,
    ColorTargetState, ColorWrites, FragmentState, MapMode, Operations,
    PollType, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipelineDescriptor, ShaderStages, TexelCopyBufferInfo,
    TexelCopyBufferLayout, Texture, TextureDescriptor, TextureSampleType,
    TextureView, TextureViewDescriptor, binding_types::texture_2d,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};

use super::*;

/// Bytes of one texel of the readback copy: two 32-bit floats.
const TEXEL: u32 = 8;
/// Row pitch of the readback buffer, padded to the copy alignment.
const ROW: u32 = (View::SIZE * TEXEL).div_ceil(256) * 256;

/// Copies the view's motion vectors into a mappable buffer on the frame it is armed for.
#[derive(Resource)]
struct MotionReadback {
    layout: BindGroupLayoutDescriptor,
    pipeline: CachedRenderPipelineId,
    texture: Texture,
    view: TextureView,
    buffer: Buffer,
    armed: bool,
}

impl MotionReadback {
    /// Builds the copy pipeline, target and buffer in the render world and schedules the copy
    /// after the transparent pass, once every writer of the motion vectors has run.
    fn install(app: &mut App) {
        let shader = app
            .world()
            .resource::<AssetServer>()
            .load::<Shader>("shaders/tests/motion_readback.wesl");
        let render = app.sub_app_mut(RenderApp);
        let world = render.world_mut();
        let device = world.resource::<RenderDevice>();
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("motion readback"),
            size: Extent3d {
                width: View::SIZE,
                height: View::SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rg32Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("motion readback"),
            size: u64::from(ROW * View::SIZE),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let layout = BindGroupLayoutDescriptor::new(
            "motion readback",
            &BindGroupLayoutEntries::single(
                ShaderStages::FRAGMENT,
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        );
        let pipeline = world.resource::<PipelineCache>().queue_render_pipeline(
            RenderPipelineDescriptor {
                label: Some("motion readback".into()),
                layout: vec![layout.clone()],
                vertex: world.resource::<FullscreenShader>().to_vertex_state(),
                fragment: Some(FragmentState {
                    shader,
                    targets: vec![Some(ColorTargetState {
                        format: TextureFormat::Rg32Float,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            },
        );
        world.insert_resource(Self {
            layout,
            pipeline,
            texture,
            view,
            buffer,
            armed: false,
        });
        render.add_systems(
            Core3d,
            Self::copy
                .after(main_transparent_pass_3d)
                .in_set(Core3dSystems::MainPass),
        );
    }

    /// Draws the motion vectors into the readback texture and copies it into the buffer.
    fn copy(
        view: ViewQuery<'_, '_, &ViewPrepassTextures>,
        readback: Option<ResMut<'_, Self>>,
        cache: Res<'_, PipelineCache>,
        device: Res<'_, RenderDevice>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let Some(mut readback) = readback else {
            return;
        };
        let (Some(motion), Some(pipeline)) = (
            view.into_inner().motion_vectors_view(),
            cache.get_render_pipeline(readback.pipeline),
        ) else {
            return;
        };
        if !readback.armed {
            return;
        }
        readback.armed = false;
        let group = device.create_bind_group(
            "motion readback",
            &cache.get_bind_group_layout(&readback.layout),
            &BindGroupEntries::single(motion),
        );
        let encoder = ctx.command_encoder();
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("motion readback"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &readback.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                ..default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            readback.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &readback.buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW),
                    rows_per_image: None,
                },
            },
            readback.texture.size(),
        );
    }

    /// Renders one frame with the copy armed and returns the motion vector of every pixel.
    fn capture(app: &mut App) -> Vec<Vec2> {
        app.sub_app_mut(RenderApp)
            .world_mut()
            .resource_mut::<Self>()
            .armed = true;
        app.update();
        let render = app.sub_app(RenderApp).world();
        let readback = render.resource::<Self>();
        assert!(!readback.armed, "the copy did not run");
        let device = render.resource::<RenderDevice>();
        let slice = readback.buffer.slice(..);
        let (send, received) = mpsc::channel();
        slice.map_async(MapMode::Read, move |result| {
            send.send(result).expect("map receiver");
        });
        device
            .poll(PollType::wait_indefinitely())
            .expect("GPU completion");
        received
            .recv()
            .expect("map callback")
            .expect("mapped readback");
        let bytes = slice.get_mapped_range().expect("mapped range");
        let texels = (0..View::SIZE)
            .flat_map(|y| (0..View::SIZE).map(move |x| (x, y)))
            .map(|(x, y)| {
                let at = (y * ROW + x * TEXEL) as usize;
                let float = |i: usize| {
                    f32::from_le_bytes(
                        bytes
                            .get(at + i..at + i + 4)
                            .and_then(|b| b.try_into().ok())
                            .expect("texel bytes"),
                    )
                };
                Vec2::new(float(0), float(4))
            })
            .collect();
        drop(bytes);
        readback.buffer.unmap();
        texels
    }
}

/// The unjittered motion vector of world point `world` (w = 0 for a direction) between two
/// camera poses, as Bevy's prepass writes it: current minus previous NDC, halved, y down.
fn expected_motion(
    clip_from_view: Mat4,
    previous: &Transform,
    current: &Transform,
    world: Vec4,
) -> Vec2 {
    let ndc = |pose: &Transform| {
        let clip = clip_from_view * pose.to_matrix().inverse() * world;
        clip.truncate().truncate() / clip.w
    };
    (ndc(current) - ndc(previous)) * Vec2::new(0.5, -0.5)
}

/// The motion vector at pixel column `x` of the center row.
fn at(motion: &[Vec2], x: u32) -> Vec2 {
    *motion
        .get((View::CENTER * View::SIZE + x) as usize)
        .expect("pixel inside the view")
}

/// A moving TAA camera: the terrain wall at its center moves with the camera, an item carried
/// with the camera stays still, and the sky moves with the camera's turn alone.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn motion_vectors_match_reprojection() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let camera = scene.views.first().expect("dry camera").1;
    let world = scene.app.world_mut();
    // Only sky behind the terrain, so off-center pixels show the background.
    let walls = world
        .query_filtered::<Entity, With<MeshMaterial3d<StandardMaterial>>>()
        .iter(world)
        .collect::<Vec<_>>();
    for entity in walls {
        world.despawn(entity);
    }
    world.entity_mut(camera).insert((
        Msaa::Off,
        TemporalAntiAliasing::default(),
        NoBackgroundMotionVectors,
    ));
    // A terrain wall six blocks ahead.
    let terrain = world.resource::<VoxelMaterials>().solid.clone();
    let wall = world.resource_mut::<Assets<Mesh>>().add(packed_rectangle(
        2.0,
        2.0,
        PackedVertex::builder().light(light(0)).build(),
    ));
    world.spawn((
        Mesh3d(wall),
        MeshMaterial3d(terrain),
        Transform::from_xyz(0., 0., -5.),
    ));
    // An item held in front of the camera, left of center, moving with it.
    let item = world.resource::<VoxelMaterials>().solid.clone();
    let held = world.resource_mut::<Assets<Mesh>>().add(packed_rectangle(
        0.1,
        0.1,
        PackedVertex::builder()
            .item_light(true)
            .paint(UNSHADED)
            .build(),
    ));
    world.spawn((
        Mesh3d(held),
        MeshMaterial3d(item),
        Transform::from_xyz(-0.12, 0., -0.7),
        ChildOf(camera),
    ));
    MotionReadback::install(&mut scene.app);
    scene.readback("settled", |_, _| {});

    let previous = *scene.app.world().get::<Transform>(camera).expect("pose");
    let current = Transform::from_xyz(
        previous.translation.x + 1.0,
        0.,
        previous.translation.z,
    )
    .with_rotation(Quat::from_rotation_y(2_f32.to_radians()));
    scene.app.world_mut().entity_mut(camera).insert(current);
    let motion = MotionReadback::capture(&mut scene.app);

    let clip_from_view = PerspectiveProjection {
        fov: View::FOV,
        near: 0.1,
        aspect_ratio: 1.0,
        ..default()
    }
    .get_clip_from_view();
    // The center ray of the current pose meets the wall plane z = -5.
    let forward = current.forward().as_vec3();
    let hit = current.translation
        + forward * ((-5. - current.translation.z) / forward.z);
    let wall =
        expected_motion(clip_from_view, &previous, &current, hit.extend(1.));
    let center = at(&motion, View::CENTER);
    assert!(
        center.abs_diff_eq(wall, 2e-3),
        "terrain {center}, expected {wall}"
    );
    assert!(wall.length() > 0.01, "the camera move must show on terrain");
    let held = at(&motion, 19);
    assert!(held.length() < 1e-3, "held item moved by {held}");
    // A direction through the sky column, from the current pose.
    let ndc_x = (58.5 / View::SIZE as f32) * 2. - 1.;
    let view_dir = (clip_from_view.inverse() * Vec4::new(ndc_x, 0., 1., 1.))
        .truncate()
        .normalize();
    let sky_dir = current.rotation * view_dir;
    let sky = expected_motion(
        clip_from_view,
        &previous,
        &current,
        sky_dir.extend(0.),
    );
    let read = at(&motion, 58);
    assert!(read.abs_diff_eq(sky, 2e-3), "sky {read}, expected {sky}");
}

/// When weather stops advancing, the last gust must not reproject forever.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn grass_motion_stops_after_one_frozen_frame() {
    use voxel_render::WeatherFrame;
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    scene.clear_fixture();
    scene.plant("LongGrass");
    scene
        .app
        .world_mut()
        .insert_resource(State::new(GameState::InGame));
    scene
        .app
        .world_mut()
        .resource_mut::<voxel_core::DayTime>()
        .advance = false;
    let camera = scene.views[0].1;
    scene.app.world_mut().entity_mut(camera).insert((
        Transform::from_xyz(0.5, 0.5, 2.1),
        TemporalAntiAliasing::default(),
        NoBackgroundMotionVectors,
    ));
    MotionReadback::install(&mut scene.app);
    scene.readback("still grass", |_, _| {});
    scene
        .app
        .world_mut()
        .resource_mut::<WeatherFrame>()
        .air
        .wind = Vec2::new(18., 0.);
    let gust = MotionReadback::capture(&mut scene.app);
    let frozen = MotionReadback::capture(&mut scene.app);
    let moving =
        |frame: &[Vec2]| frame.iter().filter(|v| v.length() > 0.002).count();
    assert!(moving(&gust) > 50, "only {} moving pixels", moving(&gust));
    assert_eq!(moving(&frozen), 0, "residual motion after freezing");
}
