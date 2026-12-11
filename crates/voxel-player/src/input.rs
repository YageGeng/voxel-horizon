//! Keyboard, mouse and cursor handling.

use std::f32::consts::FRAC_PI_2;

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};

use crate::{CameraMode, LocalPlayer, Look, MoveIntent, Player};

/// The actual window change runs after world clicks, so clicking to capture cannot mine a block.
#[derive(Message)]
pub(crate) struct CursorCapture {
    pub(crate) window: Entity,
    pub(crate) mode: CursorGrabMode,
}

impl CursorCapture {
    /// Applies the final native cursor mode once all interactions have seen the old one.
    pub(crate) fn apply(
        mut changes: MessageReader<'_, '_, Self>,
        mut windows: Query<'_, '_, &mut CursorOptions>,
    ) {
        for change in changes.read() {
            if let Ok(mut cursor) = windows.get_mut(change.window) {
                cursor.grab_mode = change.mode;
                cursor.visible = change.mode == CursorGrabMode::None;
            }
        }
    }
}

impl MoveIntent {
    /// Turns held keys and mouse motion into [`MoveIntent`] and [`Look`];
    /// in spectator mode the player receives no input.
    pub(crate) fn read(
        keys: Res<'_, ButtonInput<KeyCode>>,
        motion: Res<'_, AccumulatedMouseMotion>,
        mode: Res<'_, CameraMode>,
        cursor: Query<'_, '_, &CursorOptions, With<PrimaryWindow>>,
        mut players: Query<
            '_,
            '_,
            (&mut MoveIntent, &mut Look),
            With<LocalPlayer>,
        >,
    ) {
        let active = *mode == CameraMode::Player;
        // Headless runs have no window; treat the cursor as captured there.
        let captured = cursor
            .iter()
            .next()
            .is_none_or(|c| c.grab_mode != CursorGrabMode::None);
        for (mut intent, mut look) in &mut players {
            if !active {
                *intent = MoveIntent::default();
                continue;
            }
            *intent = MoveIntent::from(&*keys);
            if captured {
                look.turn(motion.delta);
            }
        }
    }
}

impl From<&ButtonInput<KeyCode>> for MoveIntent {
    /// WASD moves, Space jumps, left Ctrl sprints.
    fn from(keys: &ButtonInput<KeyCode>) -> Self {
        let axis = |pos: KeyCode, neg: KeyCode| {
            f32::from(u8::from(keys.pressed(pos)))
                - f32::from(u8::from(keys.pressed(neg)))
        };
        Self {
            wish: Vec2::new(
                axis(KeyCode::KeyD, KeyCode::KeyA),
                axis(KeyCode::KeyW, KeyCode::KeyS),
            ),
            jump: keys.pressed(KeyCode::Space),
            sprint: keys.pressed(KeyCode::ControlLeft),
        }
    }
}

impl Look {
    /// Turns the view by a mouse movement of `delta` pixels; pitch stops
    /// just short of straight up and down.
    fn turn(&mut self, delta: Vec2) {
        self.yaw -= delta.x * Player::MOUSE_SENSITIVITY;
        self.pitch = (self.pitch - delta.y * Player::MOUSE_SENSITIVITY)
            .clamp(-FRAC_PI_2 + 0.01, FRAC_PI_2 - 0.01);
    }
}
