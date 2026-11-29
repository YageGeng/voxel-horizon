//! Hotbar slot selection.

use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::prelude::*;
use voxel_assets::Hotbar;

/// Index of the selected hotbar slot.
#[derive(Clone, Copy, Debug, Default, Resource)]
pub struct HotbarSelection(pub usize);

impl HotbarSelection {
    /// Number keys pick a slot directly; the mouse wheel cycles slots.
    pub(crate) fn select(
        keys: Res<'_, ButtonInput<KeyCode>>,
        scroll: Res<'_, AccumulatedMouseScroll>,
        hotbar: Res<'_, Hotbar>,
        mut selection: ResMut<'_, HotbarSelection>,
    ) {
        let slots = hotbar.0.len();
        if slots == 0 {
            return;
        }
        const DIGITS: [KeyCode; 9] = [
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
        let picked = DIGITS
            .iter()
            .position(|k| keys.just_pressed(*k))
            .filter(|i| *i < slots);
        let step = match scroll.delta.y {
            y if y > 0.0 => slots - 1,
            y if y < 0.0 => 1,
            _ => 0,
        };
        let next = picked.unwrap_or((selection.0 + step) % slots);
        if next != selection.0 {
            selection.0 = next;
        }
    }
}
