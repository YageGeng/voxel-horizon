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

fn press_f4(app: &mut App) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::F4,
            logical_key: Key::F4,
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }
}

#[test]
fn spectator_controller_starts_disabled() {
    let mut app = common::player_app(true);
    assert!(!spectator_state(&mut app).0);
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
    press_f4(&mut app);
    let (enabled, yaw, pitch) = spectator_state(&mut app);
    assert!(enabled);
    assert!((yaw - 0.7).abs() < 1e-3, "{yaw}");
    assert!((pitch + 0.3).abs() < 1e-3, "{pitch}");
}

#[test]
fn hotbar_label_written_once_until_selection_changes() {
    let mut app = common::player_app(true);
    for _ in 0..3 {
        app.update();
    }
    let world = app.world_mut();
    let mut q = world.query_filtered::<Entity, With<Text>>();
    let label = q.iter(world).next().expect("hotbar label");
    let text =
        |app: &App| app.world().get::<Text>(label).expect("text").0.clone();
    assert_eq!(text(&app), "[1] log");
    let tick = app
        .world()
        .entity(label)
        .get_ref::<Text>()
        .expect("text")
        .last_changed();
    for _ in 0..5 {
        app.update();
    }
    let later = app
        .world()
        .entity(label)
        .get_ref::<Text>()
        .expect("text")
        .last_changed();
    assert_eq!(tick, later, "label rewritten without a selection change");
}
