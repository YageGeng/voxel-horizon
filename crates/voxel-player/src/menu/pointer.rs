//! Resolves pointer gestures against the last presented inventory layout.
use super::{InventoryMenu, gesture::Gesture};
use crate::{Inventory, hud::InventorySlot};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{
    PrimaryWindow, WindowEvent, WindowResized, WindowScaleFactorChanged,
};

/// Last pointer position in logical window pixels, independent of inventory change detection.
#[derive(Resource, Default)]
pub(crate) struct InventoryPointer {
    pub(crate) position: Option<Vec2>,
    layout_scale: f32,
}

impl InventoryPointer {
    /// Records the window scale that belongs to the physical rectangles used by the next input batch.
    pub(crate) fn record_layout_scale(
        pointer: ResMut<'_, Self>,
        window: Single<'_, '_, &Window, With<PrimaryWindow>>,
    ) {
        pointer
            .map_unchanged(|p| &mut p.layout_scale)
            .set_if_neq(window.scale_factor());
    }
}

/// The visible inventory grid and its current pointer gesture.
#[derive(SystemParam)]
pub(crate) struct InventoryPanel<'w, 's> {
    pointer: ResMut<'w, InventoryPointer>,
    menu: ResMut<'w, InventoryMenu>,
    slots: Query<
        'w,
        's,
        (
            &'static InventorySlot,
            &'static ComputedNode,
            &'static UiGlobalTransform,
        ),
    >,
}

impl InventoryPanel<'_, '_> {
    /// Resolves a logical pointer position against the last presented panel geometry.
    fn hit(&self, point: Vec2) -> Option<usize> {
        let physical = point * self.pointer.layout_scale;
        self.slots.iter().find_map(|(slot, node, transform)| {
            slot.panel_index()
                .filter(|_| node.contains_point(*transform, physical))
        })
    }

    /// Snapshots input ownership and seeds the position when the window or menu changes focus.
    pub(super) fn begin(&self, window: &Window) -> PanelEvents {
        let open = self.menu.open.as_ref();
        if !window.focused || self.menu.switched {
            return PanelEvents {
                position: window.cursor_position().filter(|_| window.focused),
                ..default()
            };
        }
        PanelEvents {
            active: open.is_some(),
            position: self.pointer.position,
            gesture: open.map_or(Gesture::Idle, |open| open.gesture),
        }
    }

    /// Returns whether the hotbar can receive keyboard input this frame.
    pub(super) fn gameplay(&self) -> bool {
        self.menu.accepts_game_input()
    }

    /// Publishes the final cursor and revalidates any drag snapshot against the live bag.
    pub(super) fn finish(&mut self, mut batch: PanelEvents, bag: &Inventory) {
        let Some(open) = self.menu.open.as_ref() else {
            return;
        };
        if batch
            .gesture
            .source()
            .is_some_and(|s| bag.stack(s.index) != Some(s.stack))
        {
            batch.gesture = Gesture::Idle;
        }
        let changed = batch.gesture != open.gesture;
        self.pointer
            .reborrow()
            .map_unchanged(|p| &mut p.position)
            .set_if_neq(batch.position);
        if changed {
            self.menu.open.as_mut().expect("panel is open").gesture =
                batch.gesture;
        }
    }
}

/// Cursor position and gesture at the current event, ahead of the next layout pass.
#[derive(Default)]
pub(super) struct PanelEvents {
    active: bool,
    position: Option<Vec2>,
    gesture: Gesture,
}

impl PanelEvents {
    /// Losing the window or the displayed layout cancels a pressed or dragged source.
    pub(super) fn cancel(&mut self, point: Option<Vec2>) {
        self.position = point;
        self.gesture = Gesture::Idle;
    }

    /// Keyboard shortcuts target the hovered cell unless a mouse press or drag owns it.
    pub(super) fn hovered(
        &self,
        panel: &InventoryPanel<'_, '_>,
    ) -> Option<usize> {
        if self.active
            && matches!(self.gesture, Gesture::Idle | Gesture::Selected(_))
        {
            return panel.hit(self.position?);
        }
        None
    }

    /// Applies a pointer event immediately so later inputs in the same frame see its effects.
    pub(super) fn read(
        &mut self,
        event: &WindowEvent,
        primary: Entity,
        window: &Window,
        panel: &InventoryPanel<'_, '_>,
        bag: &mut ResMut<'_, Inventory>,
    ) {
        if !self.active {
            return;
        }
        match event {
            WindowEvent::WindowResized(WindowResized {
                window: id, ..
            })
            | WindowEvent::WindowScaleFactorChanged(
                WindowScaleFactorChanged { window: id, .. },
            ) if *id == primary => {
                // PostUpdate will rebuild the physical rectangles after this batch.
                self.active = false;
                self.cancel(window.cursor_position());
            }
            WindowEvent::CursorMoved(e) if e.window == primary => {
                self.position = Some(e.position);
                self.gesture.moved(e.position);
            }
            WindowEvent::CursorLeft(e) if e.window == primary => {
                self.cancel(None)
            }
            WindowEvent::MouseButtonInput(e) if e.window == primary => {
                let Some(position) = self.position else {
                    return;
                };
                let hit = panel.hit(position);
                tracing::trace!(
                    "inventory button {:?} {:?} at {} hit slot {:?}",
                    e.button,
                    e.state,
                    position,
                    hit
                );
                if self.gesture.button(
                    e,
                    hit,
                    position,
                    bag.bypass_change_detection(),
                ) {
                    bag.set_changed();
                }
            }
            _ => {}
        }
    }
}
