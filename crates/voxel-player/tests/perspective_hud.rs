//! Transient feedback naming the camera that just took over.
mod common;

use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};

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

/// The player sees each switch, the restored mode, and a fresh hint after the timeout.
#[test]
fn switches_show_the_actual_perspective_then_hide_the_hint() {
    let mut app = common::player_app(true);
    assert!(notice(&mut app).is_none());
    for (code, key, label) in [
        (KeyCode::F5, Key::F5, "rear"),
        (KeyCode::F4, Key::F4, "spectator"),
        (KeyCode::F4, Key::F4, "rear"),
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
    // The inventory owns F5, so the ignored switch must not wake the hint.
    press(&mut app, KeyCode::KeyE, Key::Character("e".into()));
    press(&mut app, KeyCode::F5, Key::F5);
    press(&mut app, KeyCode::KeyE, Key::Character("e".into()));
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
