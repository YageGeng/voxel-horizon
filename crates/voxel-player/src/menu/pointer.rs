//! Resolves pointer gestures against the last presented inventory layout.
use super::{InventoryMenu, MenuStorage, Slot, gesture::Gesture};
use crate::hud::InventorySlot;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{
    PrimaryWindow, WindowEvent, WindowResized, WindowScaleFactorChanged,
};
use voxel_world::ChestId;

/// Last pointer position in logical window pixels, independent of inventory change detection.
#[derive(Resource, Default)]
pub(crate) struct InventoryPointer {
    pub(crate) position: Option<Vec2>,
    layout_scale: f32,
    panel: Option<Entity>,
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
    fn hit(&self, point: Vec2) -> Option<Slot> {
        let physical = point * self.pointer.layout_scale;
        self.slots.iter().find_map(|(slot, node, transform)| {
            slot.panel_slot()
                .filter(|_| node.contains_point(*transform, physical))
        })
    }

    /// The chest whose identity was captured by the panel when opened.
    pub(crate) fn chest(&self) -> Option<ChestId> {
        self.menu.chest()
    }

    /// The panel slot under the pointer with the pointer position, unless a stack is dragged.
    pub(crate) fn pointed_slot(&self) -> Option<(Slot, Vec2)> {
        let point = self.pointer.position?;
        if self.menu.dragged().is_some() {
            return None;
        }
        Some((self.hit(point)?, point))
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
            // A chest can open after input dispatch. Seed its first batch even if the
            // transition flag has already cleared and the mouse has not moved.
            position: if open.map(|o| o.panel) == self.pointer.panel {
                self.pointer.position
            } else {
                window.cursor_position()
            },
            gesture: open.map_or(Gesture::Idle, |open| open.gesture),
        }
    }

    /// Returns whether the hotbar can receive keyboard input this frame.
    pub(super) fn gameplay(&self) -> bool {
        self.menu.accepts_game_input()
    }

    /// Publishes the final cursor and revalidates any drag snapshot against the live storage.
    pub(super) fn finish(
        &mut self,
        mut batch: PanelEvents,
        storage: &MenuStorage<'_>,
    ) {
        let Some(open) = self.menu.open.as_ref() else {
            return;
        };
        if batch
            .gesture
            .source()
            .is_some_and(|s| storage.stack(s.slot) != Some(s.stack))
        {
            batch.gesture = Gesture::Idle;
        }
        let changed = batch.gesture != open.gesture;
        if self.pointer.panel != Some(open.panel) {
            self.pointer.panel = Some(open.panel);
        }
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
    ) -> Option<Slot> {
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
        storage: &mut MenuStorage<'_>,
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
                self.gesture.button(e, hit, position, storage);
            }
            _ => {}
        }
    }
}
