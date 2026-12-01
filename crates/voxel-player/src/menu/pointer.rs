//! Interprets the primary window's ordered cursor and button events against the visible grid.
use super::{InventoryMenu, gesture::Gesture};
use crate::{Inventory, hud::InventorySlot};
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

    /// Processes clicks at their event positions, including complete drags between rendered frames.
    pub(crate) fn organize(
        pointer: ResMut<'_, Self>,
        mut menu: ResMut<'_, InventoryMenu>,
        mut events: MessageReader<'_, '_, WindowEvent>,
        windows: Query<'_, '_, (Entity, &Window), With<PrimaryWindow>>,
        slots: Query<
            '_,
            '_,
            (&InventorySlot, &ComputedNode, &UiGlobalTransform),
        >,
        mut bag: ResMut<'_, Inventory>,
    ) {
        let Some(open) = menu.open.as_ref() else {
            events.clear();
            return;
        };
        let primary_window = windows.single().ok();
        let mut gesture = open.gesture;
        let mut point = pointer.position;
        if let Some((primary, window)) = primary_window
            && window.focused
            && !menu.switched
        {
            let mut focused = true;
            for event in events.read() {
                match event {
                    WindowEvent::WindowResized(WindowResized {
                        window: id,
                        ..
                    })
                    | WindowEvent::WindowScaleFactorChanged(
                        WindowScaleFactorChanged { window: id, .. },
                    ) if *id == primary => {
                        // PostUpdate will rebuild the physical slot rectangles after this batch.
                        point = window.cursor_position();
                        gesture = Gesture::Idle;
                        break;
                    }
                    WindowEvent::CursorMoved(e)
                        if e.window == primary && focused =>
                    {
                        point = Some(e.position);
                        gesture.moved(e.position);
                    }
                    WindowEvent::CursorLeft(e) if e.window == primary => {
                        point = None;
                        gesture = Gesture::Idle;
                    }
                    WindowEvent::WindowFocused(e) if e.window == primary => {
                        focused = e.focused;
                        point = None;
                        gesture = Gesture::Idle;
                    }
                    WindowEvent::MouseButtonInput(e)
                        if e.window == primary && focused =>
                    {
                        let Some(position) = point else { continue };
                        let physical = position * pointer.layout_scale;
                        let hit =
                            slots.iter().find_map(|(slot, node, transform)| {
                                slot.panel_index().filter(|_| {
                                    node.contains_point(*transform, physical)
                                })
                            });
                        tracing::trace!(
                            "inventory button {:?} {:?} at {} hit slot {:?}",
                            e.button,
                            e.state,
                            physical,
                            hit
                        );
                        // A press or rejected transfer may change the gesture alone.
                        if gesture.button(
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
            events.clear();
        } else {
            events.clear();
            gesture = Gesture::Idle;
            point = primary_window.and_then(|(_, window)| {
                window.cursor_position().filter(|_| window.focused)
            });
        }
        if bag.is_changed()
            && gesture.source().is_some_and(|source| {
                bag.stack(source.index) != Some(source.stack)
            })
        {
            gesture = Gesture::Idle;
        }
        // Pointer movement alone must not invalidate every slot's icon and label.
        pointer.map_unchanged(|p| &mut p.position).set_if_neq(point);
        if gesture != open.gesture {
            menu.open.as_mut().expect("panel is open").gesture = gesture;
        }
    }
}
