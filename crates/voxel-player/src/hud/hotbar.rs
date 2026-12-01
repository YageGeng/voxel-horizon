//! The currently held survival slot and keyboard/wheel selection.
use bevy::input::mouse::{
    MouseScrollPixelsPerLine, MouseScrollUnit, MouseWheel,
};
use bevy::prelude::*;

use crate::Inventory;

/// Index of the selected hotbar slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Resource)]
pub struct HotbarSelection(usize);

impl HotbarSelection {
    /// Selects a zero-based hotbar slot, rejecting indices in main storage or beyond.
    #[must_use]
    pub const fn new(index: usize) -> Option<Self> {
        if index < Inventory::HOTBAR {
            Some(Self(index))
        } else {
            None
        }
    }

    /// Returns the validated slot used both to display and to consume the held stack.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }

    /// Number keys override wheel input. Fractional trackpad lines carry into subsequent frames.
    pub(crate) fn select(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mut scroll: MessageReader<'_, '_, MouseWheel>,
        pixels: Res<'_, MouseScrollPixelsPerLine>,
        mut remainder: Local<'_, f32>,
        mut selection: ResMut<'_, Self>,
        menu: Res<'_, crate::menu::InventoryMenu>,
    ) {
        if !menu.accepts_game_input() {
            *remainder = 0.;
            scroll.clear();
            return;
        }
        const DIGITS: [KeyCode; Inventory::HOTBAR] = [
            KeyCode::Digit1,
            KeyCode::Digit2,
            KeyCode::Digit3,
            KeyCode::Digit4,
            KeyCode::Digit5,
            KeyCode::Digit6,
            KeyCode::Digit7,
            KeyCode::Digit8,
            KeyCode::Digit9,
        ];
        let next = if let Some(slot) =
            DIGITS.iter().position(|k| keys.just_pressed(*k))
        {
            *remainder = 0.;
            scroll.clear();
            slot
        } else {
            // Normalize each device event before combining wheel notches and touchpad pixels.
            for event in scroll.read() {
                let delta = if event.x.abs() > event.y.abs() {
                    event.x
                } else {
                    -event.y
                };
                *remainder += match event.unit {
                    MouseScrollUnit::Line => delta,
                    MouseScrollUnit::Pixel => delta / *pixels,
                };
            }
            let steps = remainder.trunc();
            if steps == 0. {
                return;
            }
            *remainder -= steps;
            (selection.0 as i64 + (steps % Inventory::HOTBAR as f32) as i64)
                .rem_euclid(Inventory::HOTBAR as i64) as usize
        };
        selection.set_if_neq(Self(next));
    }
}
