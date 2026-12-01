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
