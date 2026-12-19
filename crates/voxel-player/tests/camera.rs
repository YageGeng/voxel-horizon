//! Spectator camera switching.

mod common;

use bevy::camera_controller::free_camera::FreeCameraState;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use voxel_player::{Look, Player, SpectatorCamera};

/// `(enabled, yaw, pitch)` of the spectator controller.
fn spectator_state(app: &mut App) -> (bool, f32, f32) {
    let world = app.world_mut();
    let mut q =
        world.query_filtered::<&FreeCameraState, With<SpectatorCamera>>();
    let s = q.iter(world).next().expect("spectator");
    (s.enabled, s.yaw, s.pitch)
}

/// Sends one OS-style key press and release across distinct input frames.
fn key(app: &mut App, code: KeyCode, logical: Key) {
    keys(app, &[(code, logical)]);
}

/// Delivers chords in one frame so their behavior cannot depend on system order.
fn keys(app: &mut App, chord: &[(KeyCode, Key)]) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        for (code, logical) in chord {
            app.world_mut().write_message(KeyboardInput {
                key_code: *code,
                logical_key: logical.clone(),
                state,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
        }
        app.update();
    }
}

#[test]
fn spectator_controller_starts_disabled() {
    let mut app = common::player_app(true);
    assert!(!spectator_state(&mut app).0);
}

/// A separately added spectator camera gets the saved FOV after settings stop changing.
#[test]
fn new_spectator_camera_gets_configured_fov() {
    let mut app = common::player_app(true);
    let fov = 97_f32;
    app.world_mut().resource_mut::<voxel_ui::GameSettings>().fov = fov;
    app.update();

    // Leave the existing player camera in place so only the spectator-added condition fires.
    let camera = app
        .world_mut()
        .spawn((SpectatorCamera, Projection::default()))
        .id();
    app.update();

    let projection = app.world().get::<Projection>(camera);
    assert!(matches!(projection, Some(Projection::Perspective(lens))
        if (lens.fov - fov.to_radians()).abs() < f32::EPSILON));
}

#[test]
fn f4_enables_spectator_with_player_view() {
    let mut app = common::player_app(true);
    {
        let world = app.world_mut();
        let mut q = world.query_filtered::<&mut Look, With<Player>>();
        for mut l in q.iter_mut(world) {
            *l = Look {
                yaw: 0.7,
                pitch: -0.3,
            };
        }
    }
    app.update();
    key(&mut app, KeyCode::F4, Key::F4);
    let (enabled, yaw, pitch) = spectator_state(&mut app);
    assert!(enabled);
    assert!((yaw - 0.7).abs() < 1e-3, "{yaw}");
    assert!((pitch + 0.3).abs() < 1e-3, "{pitch}");
}

/// Exactly one active camera supplies listener transforms across both directions of an F4 switch.
#[test]
fn listener_follows_the_active_camera() {
    let mut app = common::player_app(true);
    for switches in 0..=2 {
        if switches > 0 {
            key(&mut app, KeyCode::F4, Key::F4);
        }
        let world = app.world_mut();
        let mut listeners = world.query_filtered::<(&Camera, Has<SpectatorCamera>), With<SpatialListener>>();
        let (camera, is_spectator) =
            listeners.single(world).expect("one listener");
        assert!(camera.is_active);
        assert_eq!(is_spectator, switches == 1);
    }
}

/// All nine key labels persist, including empty slots, and idle frames do no text layout.
#[test]
fn nine_hotbar_digits_persist_without_idle_text_changes() {
    let mut app = common::player_app(true);
    app.update();
    let world = app.world_mut();
    let mut query = world.query::<(Entity, &Text)>();
    let mut digits: Vec<_> = query
        .iter(world)
        .filter_map(|(id, text)| {
            text.parse::<u8>().ok().map(|digit| (digit, id))
        })
        .collect();
    digits.sort_by_key(|(digit, _)| *digit);
    assert_eq!(
        digits.iter().map(|(d, _)| *d).collect::<Vec<_>>(),
        (1..=9).collect::<Vec<_>>()
    );
    let (_, label) = digits[0];
    let tick = |app: &App| {
        app.world()
            .entity(label)
            .get_ref::<Text>()
            .unwrap()
            .last_changed()
    };
    let initial = tick(&app);
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(initial, tick(&app));
}

/// F4 leaves the chosen F5 view intact; F5 cannot hijack the spectator or the inventory.
#[test]
fn rear_perspective_is_retained_across_spectator_and_ignored_by_menus() {
    use voxel_player::PlayerView;
    let mut app = common::player_app(true);
    key(&mut app, KeyCode::F5, Key::F5);
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    key(&mut app, KeyCode::F4, Key::F4);
    key(&mut app, KeyCode::F5, Key::F5);
    assert!(spectator_state(&mut app).0);
    key(&mut app, KeyCode::F4, Key::F4);
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    key(&mut app, KeyCode::KeyE, Key::Character("e".into()));
    key(&mut app, KeyCode::F5, Key::F5);
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    key(&mut app, KeyCode::KeyE, Key::Character("e".into()));
    key(&mut app, KeyCode::F5, Key::F5);
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::First);
}

/// Reads the player camera in its own axes, relative to the eye at the player's feet.
fn lens_offset(app: &mut App) -> Vec3 {
    let w = app.world_mut();
    let lens = w
        .query_filtered::<&Transform, With<voxel_player::PlayerCamera>>()
        .single(w)
        .expect("single player lens");
    lens.rotation.inverse() * (lens.translation - Vec3::Y * Player::EYE_HEIGHT)
}

/// An unloaded cell blocks the back lens without moving the feet or rotating the body collider.
#[test]
fn rear_lens_stops_at_loaded_boundary_without_moving_body() {
    use voxel_player::{PhysicsPos, PlayerCamera};
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(2.5, common::FEET, 30.5));
    app.update();
    let collider = |app: &mut App| {
        let w = app.world_mut();
        w.query_filtered::<&PhysicsPos, With<Player>>()
            .single(w)
            .unwrap()
            .body()
    };
    let before = collider(&mut app);
    key(&mut app, KeyCode::F5, Key::F5);
    let w = app.world_mut();
    let lens = w
        .query_filtered::<&Transform, With<PlayerCamera>>()
        .single(w)
        .unwrap();
    assert!((1.2..1.5).contains(&lens.translation.z));
    assert_eq!(before, collider(&mut app));
}

/// Leaving the obstacle eases the rear lens outward instead of popping to full distance.
#[test]
fn rear_lens_recovers_without_popping() {
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(2.5, common::FEET, 30.5));
    key(&mut app, KeyCode::F5, Key::F5);
    let clipped = lens_offset(&mut app).z;
    assert!((1.2..1.5).contains(&clipped), "{clipped}");
    common::place_player(&mut app, Vec3::new(2.5, common::FEET, 8.5));
    app.update();
    let released = lens_offset(&mut app).z;
    assert!(released > clipped && released < 4.5, "{released}");
    for _ in 0..48 {
        app.update();
    }
    assert!((lens_offset(&mut app).z - 4.5).abs() < 0.001);
}

/// F4 owns a simultaneous chord in either mode. Returning restores even an externally changed lens.
#[test]
fn spectator_chords_and_first_person_reentry_restore_the_selected_lens() {
    use voxel_player::{PlayerCamera, PlayerView};
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(4.5, common::FEET, 4.5));
    let f4 = (KeyCode::F4, Key::F4);
    let f5 = (KeyCode::F5, Key::F5);
    key(&mut app, KeyCode::F5, Key::F5);
    for expected_spectator in [true, false, true] {
        keys(&mut app, &[f4.clone(), f5.clone()]);
        assert_eq!(spectator_state(&mut app).0, expected_spectator);
        assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    }
    app.insert_resource(PlayerView::First);
    app.update();
    key(&mut app, KeyCode::F4, Key::F4);
    let w = app.world_mut();
    assert_eq!(
        w.query_filtered::<&Transform, With<PlayerCamera>>()
            .single(w)
            .unwrap()
            .translation,
        Vec3::Y * Player::EYE_HEIGHT
    );
}

/// Interpolation and the rear clearance query leave unchanged transforms clean.
#[test]
fn idle_feet_and_camera_keep_their_change_ticks() {
    use voxel_player::PlayerCamera;
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(4.5, common::FEET, 4.5));
    key(&mut app, KeyCode::F5, Key::F5);
    let w = app.world_mut();
    let feet = w
        .query_filtered::<Entity, With<Player>>()
        .single(w)
        .unwrap();
    let camera = w
        .query_filtered::<Entity, With<PlayerCamera>>()
        .single(w)
        .unwrap();
    let ticks = |app: &App| {
        [feet, camera].map(|id| {
            app.world()
                .entity(id)
                .get_ref::<Transform>()
                .unwrap()
                .last_changed()
        })
    };
    let before = ticks(&app);
    app.update();
    assert_eq!(ticks(&app), before);
}

/// A parked camera immediately reacts to terrain and lens edits, then eases out while the path is stable.
#[test]
fn idle_rear_lens_rechecks_edited_blocks_and_projection() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_block::BlockId;
    use voxel_player::PlayerCamera;
    use voxel_world::VoxelWorld;

    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(8.5, common::FEET, 8.5));
    key(&mut app, KeyCode::F5, Key::F5);
    for _ in 0..4 {
        app.update();
    }
    let stone = common::id(&app, "stone");
    let wall = |app: &mut App, id| {
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(IVec3::new(8, common::GROUND + 1, 10), id)
            })
            .unwrap()
            .unwrap();
    };
    wall(&mut app, stone);
    app.update();
    let clipped = lens_offset(&mut app).z;
    assert!((1.0..1.5).contains(&clipped), "{clipped}");
    app.update();
    let w = app.world_mut();
    let mut projection = w
        .query_filtered::<&mut Projection, With<PlayerCamera>>()
        .single_mut(w)
        .unwrap();
    let Projection::Perspective(lens) = &mut *projection else {
        panic!("perspective lens");
    };
    lens.near *= 2.;
    app.update();
    let wider = lens_offset(&mut app).z;
    assert!(wider > 0. && wider < clipped);
    wall(&mut app, BlockId::AIR);
    app.update();
    let released = lens_offset(&mut app).z;
    assert!(released > wider && released < 4.5);
    for _ in 0..48 {
        app.update();
    }
    assert!((lens_offset(&mut app).z - 4.5).abs() < 0.001);
}

/// The front view puts the lens ahead of the player's eyes, looking back at them.
#[test]
fn front_view_faces_the_player() {
    use voxel_player::{PlayerCamera, PlayerView};

    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(4.5, common::FEET, 4.5));
    *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Front;
    app.update();
    let world = app.world_mut();
    let look = *world
        .query_filtered::<&Look, With<Player>>()
        .single(world)
        .expect("one player");
    let lens = *world
        .query_filtered::<&Transform, With<PlayerCamera>>()
        .single(world)
        .expect("one lens");
    let gaze = look.rotation() * Vec3::NEG_Z;
    let ahead = (lens.translation - Vec3::Y * Player::EYE_HEIGHT).dot(gaze);
    assert!(ahead > 1., "the lens is {ahead} ahead of the eyes");
    assert!(lens.forward().dot(gaze) < -0.9, "the lens looks back");
}
