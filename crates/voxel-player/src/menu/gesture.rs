//! Inventory pointer gestures keep both slots intact until a destination is confirmed.
use super::{MenuStorage, Slot};
use crate::{ItemStack, TransferAmount};
use bevy::input::{ButtonState, mouse::MouseButtonInput};
use bevy::prelude::{MouseButton, Vec2};

/// The exact contents the player saw when picking a source cell.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Source {
    pub(super) slot: Slot,
    pub(super) stack: ItemStack,
}

impl Source {
    /// Snapshots a nonempty cell for a click selection or drag.
    fn at(slot: Slot, storage: &MenuStorage<'_>) -> Option<Self> {
        storage.stack(slot).map(|stack| Self { slot, stack })
    }

    /// Revalidates the source immediately before transferring against the live destination.
    fn transfer(
        self,
        storage: &mut MenuStorage<'_>,
        to: Slot,
        amount: TransferAmount,
    ) {
        if storage.stack(self.slot) == Some(self.stack) {
            storage.transfer(self.slot, to, amount);
        }
    }
}

/// One left-button gesture may become a click or a drag, never both.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Gesture {
    #[default]
    Idle,
    Selected(Source),
    Pressed {
        slot: Slot,
        origin: Vec2,
        item: Option<Source>,
        selected: Option<Source>,
    },
    Dragging(Source),
}

impl Gesture {
    /// Returns the cell to highlight before and during a transfer.
    pub(super) fn source(self) -> Option<Source> {
        match self {
            Self::Idle => None,
            Self::Selected(source) | Self::Dragging(source) => Some(source),
            Self::Pressed { selected, item, .. } => selected.or(item),
        }
    }

    /// Applies a button transition to the gesture and its live containers.
    pub(super) fn button(
        &mut self,
        event: &MouseButtonInput,
        cell: Option<Slot>,
        position: Vec2,
        storage: &mut MenuStorage<'_>,
    ) {
        match (event.button, event.state) {
            (MouseButton::Left, ButtonState::Pressed) => {
                self.press(cell, position, storage)
            }
            (MouseButton::Left, ButtonState::Released) => {
                self.release(cell, storage)
            }
            (MouseButton::Right, ButtonState::Pressed) => {
                self.distribute(cell, storage)
            }
            _ => {}
        }
    }

    /// Records a candidate without changing either inventory cell.
    fn press(
        &mut self,
        cell: Option<Slot>,
        point: Vec2,
        storage: &MenuStorage<'_>,
    ) {
        if matches!(self, Self::Pressed { .. } | Self::Dragging(_)) {
            return;
        }
        *self = cell.map_or(Self::Idle, |slot| Self::Pressed {
            slot,
            origin: point,
            item: Source::at(slot, storage),
            selected: self.source(),
        });
    }

    /// Distinguishes a deliberate drag from click jitter in logical window pixels.
    pub(super) fn moved(&mut self, point: Vec2) {
        const THRESHOLD: f32 = 4.;
        if let Self::Pressed { origin, item, .. } = *self
            && point.distance_squared(origin) >= THRESHOLD * THRESHOLD
        {
            *self = item.map_or(Self::Idle, Self::Dragging);
        }
    }

    /// Finishes one gesture, consuming its state before applying any transfer.
    fn release(&mut self, target: Option<Slot>, storage: &mut MenuStorage<'_>) {
        let gesture = std::mem::take(self);
        let Some(to) = target else { return };
        match gesture {
            Self::Dragging(source) => {
                source.transfer(storage, to, TransferAmount::Stack);
            }
            Self::Pressed {
                slot,
                selected,
                item,
                ..
            } if slot == to => {
                if let Some(source) = selected {
                    source.transfer(storage, to, TransferAmount::Stack);
                    return;
                }
                if let Some(source) = item
                    && storage.stack(slot) == Some(source.stack)
                {
                    *self = Self::Selected(source);
                }
            }
            // An unmatched release cannot repeat a completed click or drop.
            Self::Selected(_) | Self::Idle => *self = gesture,
            _ => {}
        }
    }

    /// Right click distributes one item only from an already completed click selection.
    fn distribute(
        &mut self,
        target: Option<Slot>,
        storage: &mut MenuStorage<'_>,
    ) {
        let (Self::Selected(source), Some(to)) = (*self, target) else {
            return;
        };
        if storage.stack(source.slot) != Some(source.stack) {
            *self = Self::Idle;
            return;
        }
        if !storage.transfer(source.slot, to, TransferAmount::One) {
            return;
        }
        *self =
            Source::at(source.slot, storage).map_or(Self::Idle, Self::Selected);
    }
}
