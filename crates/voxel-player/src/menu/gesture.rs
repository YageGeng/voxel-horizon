//! Inventory pointer gestures keep both slots intact until a destination is confirmed.
use crate::{Inventory, ItemStack, TransferAmount};
use bevy::input::{ButtonState, mouse::MouseButtonInput};
use bevy::prelude::{MouseButton, Vec2};

/// The exact contents the player saw when picking a source cell.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Source {
    pub(super) index: usize,
    pub(super) stack: ItemStack,
}

impl Source {
    /// Snapshots a nonempty cell for a click selection or drag.
    fn at(index: usize, bag: &Inventory) -> Option<Self> {
        bag.stack(index).map(|stack| Self { index, stack })
    }

    /// Revalidates the source immediately before transferring against the live destination.
    fn transfer(
        self,
        bag: &mut Inventory,
        to: usize,
        amount: TransferAmount,
    ) -> bool {
        bag.stack(self.index) == Some(self.stack)
            && bag.transfer(self.index, to, amount)
    }
}

/// One left-button gesture may become a click or a drag, never both.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Gesture {
    #[default]
    Idle,
    Selected(Source),
    Pressed {
        slot: usize,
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

    /// Applies a button transition and reports only committed inventory mutations.
    pub(super) fn button(
        &mut self,
        event: &MouseButtonInput,
        cell: Option<usize>,
        position: Vec2,
        bag: &mut Inventory,
    ) -> bool {
        match (event.button, event.state) {
            (MouseButton::Left, ButtonState::Pressed) => {
                self.press(cell, position, bag);
                false
            }
            (MouseButton::Left, ButtonState::Released) => {
                self.release(cell, bag)
            }
            (MouseButton::Right, ButtonState::Pressed) => {
                self.distribute(cell, bag)
            }
            _ => false,
        }
    }

    /// Records a candidate without changing either inventory cell.
    fn press(&mut self, cell: Option<usize>, point: Vec2, bag: &Inventory) {
        if matches!(self, Self::Pressed { .. } | Self::Dragging(_)) {
            return;
        }
        *self = cell.map_or(Self::Idle, |slot| Self::Pressed {
            slot,
            origin: point,
            item: Source::at(slot, bag),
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
    fn release(&mut self, target: Option<usize>, bag: &mut Inventory) -> bool {
        let gesture = std::mem::take(self);
        let Some(to) = target else { return false };
        match gesture {
            Self::Dragging(source) => {
                return source.transfer(bag, to, TransferAmount::Stack);
            }
            Self::Pressed {
                slot,
                selected,
                item,
                ..
            } if slot == to => {
                if let Some(source) = selected {
                    return source.transfer(bag, to, TransferAmount::Stack);
                }
                if let Some(source) = item
                    && bag.stack(slot) == Some(source.stack)
                {
                    *self = Self::Selected(source);
                }
            }
            // An unmatched release cannot repeat a completed click or drop.
            Self::Selected(_) | Self::Idle => *self = gesture,
            _ => {}
        }
        false
    }

    /// Right click distributes one item only from an already completed click selection.
    fn distribute(
        &mut self,
        target: Option<usize>,
        bag: &mut Inventory,
    ) -> bool {
        let (Self::Selected(source), Some(to)) = (*self, target) else {
            return false;
        };
        if bag.stack(source.index) != Some(source.stack) {
            *self = Self::Idle;
            return false;
        }
        if !bag.transfer(source.index, to, TransferAmount::One) {
            return false;
        }
        *self =
            Source::at(source.index, bag).map_or(Self::Idle, Self::Selected);
        true
    }
}
