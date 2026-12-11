//! GPU regression for adding a terrain environment to an already-rendering camera.
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use bevy::{
    app::PluginsState,
    camera::RenderTarget,
    core_pipeline::tonemapping::Tonemapping,
    prelude::*,
    render::{
        RenderPlugin,
        error_handler::RenderErrorHandler,
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::{TextureFormat, TextureUsages},
        view::{
            NoIndirectDrawing,
            screenshot::{Screenshot, ScreenshotCaptured},
        },
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use voxel_render::CameraEnvironment;
use voxel_scene::TerrainOrder;

/// Requires a visible white cube on the offscreen target, so an empty or abandoned pass cannot pass.
fn capture(app: &mut App, target: &Handle<Image>, deadline: Instant) {
    let (send, received) = mpsc::channel();
    loop {
        let send = send.clone();
        app.world_mut()
            .spawn(Screenshot::image(target.clone()))
            .observe(move |event: On<'_, '_, ScreenshotCaptured>| {
                let pixel = event
                    .image
                    .get_color_at(16, 16)
                    .expect("center pixel")
                    .to_srgba();
                send.send(pixel.red.min(pixel.green).min(pixel.blue))
                    .expect("readback receiver");
            });
        loop {
            assert!(
                Instant::now() < deadline,
                "terrain camera readback timed out"
            );
            app.update();
            if let Ok(brightness) = received.try_recv() {
                if brightness > 0.8 {
                    return;
                }
                // Initial readbacks may arrive before the mesh and its pipeline are ready.
                break;
            }
        }
    }
}

/// Both component orders must keep drawing through Bevy's cached preprocessing buffers.
#[test]
#[ignore = "requires a graphics adapter with render readback"]
fn camera_backend_survives_late_environment() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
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
    .add_plugins(TerrainOrder::Near)
    .insert_resource(RenderErrorHandler(|error, _, _| {
        panic!("terrain GPU validation: {}", error.description)
    }));
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.plugins_state() == PluginsState::Adding {
        assert!(Instant::now() < deadline, "renderer startup timed out");
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    let world = app.world_mut();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            unlit: true,
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        },
    );
    world.spawn((Mesh3d(mesh), MeshMaterial3d(material)));
    for early in [false, true] {
        let world = app.world_mut();
        let mut image = Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target = world.resource_mut::<Assets<Image>>().add(image);
        let mut entity = world.spawn_empty();
        if early {
            entity.insert(CameraEnvironment::default());
        }
        let camera = entity
            .insert((
                Camera3d::default(),
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::BLACK),
                    ..default()
                },
                Tonemapping::None,
                Msaa::Off,
                RenderTarget::Image(target.clone().into()),
                Transform::from_xyz(0., 0., 3.),
            ))
            .id();
        capture(&mut app, &target, deadline);
        if !early {
            app.world_mut()
                .entity_mut(camera)
                .insert(CameraEnvironment::default());
            capture(&mut app, &target, deadline);
        }
        assert_eq!(
            app.world().get::<NoIndirectDrawing>(camera).is_some(),
            early
        );
        app.world_mut().despawn(camera);
    }
}
