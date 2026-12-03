//! Physical camera controls, transient view feedback and viewport-relative crosshair placement.
mod common;

use bevy::{
    camera::{RenderTargetInfo, Viewport},
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};
use voxel_block::Face;
use voxel_physics::RayHit;
use voxel_player::{CameraMode, Player, PlayerCamera, PlayerView, Target};

/// Sends a press and release on separate frames, just as the window input plugin does.
fn press(app: &mut App, key_code: KeyCode, logical_key: Key) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key: logical_key.clone(),
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }
}

/// Returns the visible mode label, independently of its wording outside the perspective name.
fn notice(app: &mut App) -> Option<String> {
    let w = app.world_mut();
    w.query::<(&Name, &Text, &Visibility)>()
        .iter(w)
        .find(|(name, _, visible)| {
            name.as_str() == "Camera perspective"
                && **visible != Visibility::Hidden
        })
        .map(|(_, label, _)| label.0.to_lowercase())
}

/// The player can see both shoulders, the restored mode, and a fresh hint after the timeout.
#[test]
fn switches_show_the_actual_perspective_then_hide_the_hint() {
    let mut app = common::player_app(true);
    assert!(notice(&mut app).is_none());
    for (code, key, label) in [
        (KeyCode::F5, Key::F5, "rear"),
        (KeyCode::F5, Key::F5, "right shoulder"),
        (KeyCode::KeyU, Key::Character("u".into()), "left shoulder"),
        (KeyCode::F4, Key::F4, "spectator"),
        (KeyCode::F4, Key::F4, "left shoulder"),
        (KeyCode::F5, Key::F5, "first person"),
    ] {
        press(&mut app, code, key);
        assert!(
            notice(&mut app).is_some_and(|text| text.contains(label)),
            "{label}"
        );
    }
    for _ in 0..125 {
        app.update();
    }
    assert!(notice(&mut app).is_none());
    press(&mut app, KeyCode::KeyU, Key::Character("u".into()));
    assert!(
        notice(&mut app).is_none(),
        "an ignored switch must not wake the hint"
    );
    press(&mut app, KeyCode::F5, Key::F5);
    assert!(notice(&mut app).is_some());
    press(&mut app, KeyCode::KeyE, Key::Character("e".into()));
    assert!(
        notice(&mut app).is_none(),
        "opening inventory dismisses the hint"
    );
}

/// Reads the crosshair's translation in physical viewport pixels under the specified UI scale.
fn crosshair_offset(app: &mut App, size: Vec2, scale: f32) -> Vec2 {
    let w = app.world_mut();
    let (_, transform) = w
        .query::<(&Node, &UiTransform)>()
        .iter(w)
        .find(|(node, _)| node.left == percent(50) && node.top == percent(50))
        .expect("centered crosshair");
    transform
        .compute_affine(scale, Vec2::ZERO, size, default(), default())
        .translation
}

/// The current-frame lens pose, sub-viewport and scale determine the reticle only in shoulder view.
#[test]
fn crosshair_tracks_hits_without_dpi_drift_or_a_stale_camera_pose() {
    let mut app = common::player_app(true);
    press(&mut app, KeyCode::F5, Key::F5);
    press(&mut app, KeyCode::F5, Key::F5);
    let w = app.world_mut();
    let player = w
        .query_filtered::<Entity, With<Player>>()
        .single(w)
        .unwrap();
    let camera = w
        .query_filtered::<Entity, With<PlayerCamera>>()
        .single(w)
        .unwrap();
    let size = UVec2::new(800, 400);
    let mut lens = w.get_mut::<Camera>(camera).unwrap();
    lens.computed.target_info = Some(RenderTargetInfo {
        physical_size: UVec2::new(1920, 1080),
        scale_factor: 2.,
    });
    lens.computed.clip_from_view =
        bevy::camera::CameraProjection::get_clip_from_view(
            &PerspectiveProjection {
                fov: std::f32::consts::FRAC_PI_2,
                aspect_ratio: 2.,
                near: 0.1,
                ..default()
            },
        );
    lens.viewport = Some(Viewport {
        physical_position: UVec2::new(180, 60),
        physical_size: size,
        ..default()
    });
    w.insert_resource(UiScale(1.5));
    w.entity_mut(player)
        .insert(Transform::from_xyz(0.25, 0., 0.));
    w.entity_mut(camera)
        .insert(Transform::from_xyz(0.75, 0., 0.));
    w.insert_resource(Target(Some(RayHit {
        cell: IVec3::new(0, 1, -5),
        face: Face::South,
        point: Vec3::new(0., 1., -5.),
    })));
    w.run_schedule(PostUpdate);
    // A 90-degree vertical FOV maps one block at depth five to 40 of the 400 physical pixels.
    assert!(
        crosshair_offset(&mut app, size.as_vec2(), 3.)
            .abs_diff_eq(Vec2::new(-40., -40.), 0.001)
    );
    app.world_mut().insert_resource(UiScale(0.75));
    app.world_mut()
        .entity_mut(camera)
        .insert(Transform::from_xyz(-1.25, 0., 0.));
    app.world_mut().run_schedule(PostUpdate);
    assert!(
        crosshair_offset(&mut app, size.as_vec2(), 1.5)
            .abs_diff_eq(Vec2::new(40., -40.), 0.001)
    );
    // Keep the same valid hit: switching away must independently reset the cached translation.
    for (mode, view) in [
        (CameraMode::Spectator, PlayerView::Shoulder),
        (CameraMode::Player, PlayerView::First),
        (CameraMode::Player, PlayerView::Rear),
    ] {
        app.insert_resource(CameraMode::Player)
            .insert_resource(PlayerView::Shoulder);
        app.world_mut().run_schedule(PostUpdate);
        assert!(crosshair_offset(&mut app, size.as_vec2(), 1.5).x > 30.);
        app.insert_resource(mode).insert_resource(view);
        app.world_mut().run_schedule(PostUpdate);
        assert_eq!(crosshair_offset(&mut app, size.as_vec2(), 1.5), Vec2::ZERO);
    }
    app.insert_resource(PlayerView::Shoulder);
    app.world_mut().insert_resource(Target(None));
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(crosshair_offset(&mut app, size.as_vec2(), 1.5), Vec2::ZERO);
}

/// The same eye-selected stone must give different visual feedback on either side of a pillar.
#[test]
fn foreground_pillar_warns_without_changing_the_eye_target() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_player::ShoulderSide;
    use voxel_world::VoxelWorld;

    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(8.8, 0., 8.5));
    app.insert_resource(PlayerView::Shoulder);
    let w = app.world_mut();
    let mut camera = w
        .query_filtered::<&mut Camera, With<PlayerCamera>>()
        .single_mut(w)
        .unwrap();
    camera.computed.clip_from_view =
        bevy::camera::CameraProjection::get_clip_from_view(
            &PerspectiveProjection::default(),
        );
    let wall = IVec3::new(8, 1, 4);
    let pillar = IVec3::new(9, 1, 7);
    let edit = |app: &mut App, cell, name| {
        let state = common::id(app, name);
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, state)
            })
            .unwrap()
            .unwrap();
    };
    edit(&mut app, wall, "stone");
    edit(&mut app, pillar, "stone");
    let check = |app: &mut App, blocked| {
        let w = app.world_mut();
        assert_eq!(w.resource::<Target>().0.unwrap().cell, wall);
        let (_, transform, lines) = w
            .query::<(&Node, &UiTransform, &Children)>()
            .iter(w)
            .find(|(node, _, _)| {
                node.left == percent(50) && node.top == percent(50)
            })
            .unwrap();
        assert_eq!(
            transform.rotation,
            if blocked {
                Rot2::FRAC_PI_4
            } else {
                Rot2::IDENTITY
            }
        );
        for line in lines {
            let color = w.get::<BackgroundColor>(*line).unwrap().0.to_srgba();
            assert_eq!(
                color.red > color.green && color.green > color.blue,
                blocked
            );
        }
    };
    app.update();
    check(&mut app, true);
    // Changing just the intervening geometry must invalidate an otherwise identical view.
    edit(&mut app, pillar, "glass");
    app.update();
    check(&mut app, false);
    edit(&mut app, pillar, "stone");
    app.update();
    check(&mut app, true);
    app.insert_resource(ShoulderSide::Left);
    for _ in 0..16 {
        app.update();
    }
    check(&mut app, false);
}
