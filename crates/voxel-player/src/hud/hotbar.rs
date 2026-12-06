//! The currently held survival slot and keyboard/wheel selection.
use bevy::ecs::system::SystemParam;
use bevy::input::mouse::{
    MouseScrollPixelsPerLine, MouseScrollUnit, MouseWheel,
};
use bevy::prelude::*;

use crate::Inventory;

/// Index of the selected hotbar slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Resource)]
pub struct HotbarSelection(usize);

impl HotbarSelection {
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
}

impl TryFrom<KeyCode> for HotbarSelection {
    type Error = KeyCode;

    /// Maps the physical number row onto the nine survival cells.
    fn try_from(key: KeyCode) -> Result<Self, Self::Error> {
        Self::DIGITS
            .iter()
            .position(|&digit| digit == key)
            .map(Self)
            .ok_or(key)
    }
}

/// Advances the selected cell and the fractional wheel position together.
#[derive(SystemParam)]
pub(crate) struct HotbarControls<'w, 's> {
    pub(crate) selection: ResMut<'w, HotbarSelection>,
    pub(crate) remainder: Local<'s, f32>,
    pixels: Res<'w, MouseScrollPixelsPerLine>,
}

impl HotbarControls<'_, '_> {
    /// Direct number selection discards any fractional movement from before the key.
    pub(crate) fn select(&mut self, selection: HotbarSelection) {
        self.selection.set_if_neq(selection);
        *self.remainder = 0.;
    }

    /// Adds a wheel event to the fractional position and returns the whole steps it
    /// completes, positive downward or rightward, keeping the fraction for the next event.
    pub(crate) fn steps(&mut self, wheel: &MouseWheel) -> i32 {
        let delta = if wheel.x.abs() > wheel.y.abs() {
            wheel.x
        } else {
            -wheel.y
        };
        *self.remainder += match wheel.unit {
            MouseScrollUnit::Line => delta,
            MouseScrollUnit::Pixel => delta / *self.pixels,
        };
        let steps = self.remainder.trunc();
        *self.remainder -= steps;
        // Saturates on absurd deltas, which still select a valid slot.
        steps as i32
    }

    /// Moves the selection by the wheel's whole steps, wrapping around the hotbar.
    pub(crate) fn scroll(&mut self, wheel: &MouseWheel) {
        let steps = self.steps(wheel);
        if steps != 0 {
            let index = (self.selection.0 as i64 + i64::from(steps))
                .rem_euclid(Inventory::HOTBAR as i64)
                as usize;
            self.selection.set_if_neq(HotbarSelection(index));
        }
    }
}
