//! Resolves pointer gestures against the last presented menu layout.
use super::gesture::{MenuMouse, Pointed};
use super::{InventoryMenu, MenuLayout, MenuStorage};
use crate::hud::{InventorySlot, MenuFrame};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{
    PrimaryWindow, WindowEvent, WindowResized, WindowScaleFactorChanged,
};
use voxel_inventory::{Button, MenuSlot, TransferAmount};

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

/// The visible menu, its cells and the mouse over it.
#[derive(SystemParam)]
pub(crate) struct InventoryPanel<'w, 's> {
    pointer: ResMut<'w, InventoryPointer>,
    menu: ResMut<'w, InventoryMenu>,
    /// Wall-clock time, which double clicks are timed by.
    time: Res<'w, Time<Real>>,
    slots: Query<
        'w,
        's,
        (
            Entity,
            &'static InventorySlot,
            &'static ComputedNode,
            &'static UiGlobalTransform,
        ),
    >,
    frames: Query<
        'w,
        's,
        (&'static ComputedNode, &'static UiGlobalTransform),
        With<MenuFrame>,
    >,
}

impl InventoryPanel<'_, '_> {
    /// The visible cell and its menu slot at a logical position in the last presented geometry.
    fn cell(&self, point: Vec2) -> Option<(Entity, MenuSlot)> {
        let physical = point * self.pointer.layout_scale;
        self.slots
            .iter()
            .find_map(|(entity, cell, node, transform)| {
                let slot = cell.menu?;
                node.contains_point(*transform, physical)
                    .then_some((entity, slot))
            })
    }

    /// What lies under a logical pointer position: a menu slot, the panel or the world.
    fn pointed(&self, point: Vec2) -> Pointed {
        if let Some((_, slot)) = self.cell(point) {
            return Pointed::Slot(slot);
        }
        let physical = point * self.pointer.layout_scale;
        if self
            .frames
            .iter()
            .any(|(node, transform)| node.contains_point(*transform, physical))
        {
            Pointed::Frame
        } else {
            Pointed::Outside
        }
    }

    /// The block whose menu the panel shows.
    pub(crate) fn block(&self) -> Option<super::MenuBlock> {
        self.menu.block()
    }

    /// The open menu's layout; with none open, the player's own, whose hotbar the drop key
    /// throws from.
    pub(super) fn layout(&self) -> &'static MenuLayout {
        self.menu.layout().unwrap_or(&MenuLayout::INVENTORY)
    }

    /// The hovered cell entity, its hint when empty, and the logical pointer position.
    pub(crate) fn pointed_slot(
        &self,
    ) -> Option<(Entity, Option<&'static str>, Vec2)> {
        let point = self.pointer.position?;
        let (cell, slot) = self.cell(point)?;
        Some((cell, self.layout().hint(slot.section), point))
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
            // Only a menu's slots take pointer input; settings use their own widgets.
            active: self.menu.layout().is_some(),
            // A chest can open after input dispatch. Seed its first batch even if the
            // transition flag has already cleared and the mouse has not moved.
            position: if open.map(|o| o.panel) == self.pointer.panel {
                self.pointer.position
            } else {
                window.cursor_position()
            },
            mouse: open.map(|open| open.mouse.clone()).unwrap_or_default(),
        }
    }

    /// Returns whether the hotbar can receive keyboard input this frame.
    pub(super) fn gameplay(&self) -> bool {
        self.menu.accepts_game_input()
    }

    /// Publishes the final cursor and mouse, replanning a spread against the live storage.
    pub(super) fn finish(
        &mut self,
        mut batch: PanelEvents,
        storage: &mut MenuStorage<'_>,
    ) {
        let Some(open) = self.menu.open.as_ref() else {
            return;
        };
        if batch.mouse.plan().is_some() {
            storage.act(|menu| batch.mouse.replan(menu));
        }
        let changed = batch.mouse != open.mouse;
        if self.pointer.panel != Some(open.panel) {
            self.pointer.panel = Some(open.panel);
        }
        self.pointer
            .reborrow()
            .map_unchanged(|p| &mut p.position)
            .set_if_neq(batch.position);
        if changed {
            self.menu.open.as_mut().expect("panel is open").mouse = batch.mouse;
        }
    }
}

/// Cursor position and mouse at the current event, ahead of the next layout pass.
#[derive(Default)]
pub(super) struct PanelEvents {
    /// Whether a menu takes this batch's pointer input.
    pub(super) active: bool,
    position: Option<Vec2>,
    mouse: MenuMouse,
}

impl PanelEvents {
    /// Losing the window or the displayed layout cancels a held gesture.
    pub(super) fn cancel(&mut self, point: Option<Vec2>) {
        self.position = point;
        self.mouse.cancel();
    }

    /// Keyboard and wheel shortcuts target the hovered slot unless a held button owns it.
    pub(super) fn hovered(
        &self,
        panel: &InventoryPanel<'_, '_>,
    ) -> Option<MenuSlot> {
        if self.active && self.mouse.is_idle() {
            return panel.cell(self.position?).map(|(_, slot)| slot);
        }
        None
    }

    /// Converts remote clicks to ordered intents without touching a predicted slot.
    pub(super) fn remote(
        &mut self,
        event: &WindowEvent,
        primary: Entity,
        panel: &InventoryPanel<'_, '_>,
        kind: voxel_inventory::ContainerKind,
        shift: bool,
    ) -> Option<voxel_inventory::ContainerOp> {
        use voxel_inventory::{ContainerOp, ContainerSlot};
        if !self.active {
            return None;
        }
        match event {
            WindowEvent::CursorMoved(e) if e.window == primary => {
                self.position = Some(e.position)
            },
            WindowEvent::CursorLeft(e) if e.window == primary => {
                self.cancel(None)
            },
            WindowEvent::WindowResized(e) if e.window == primary => {
                self.active = false
            },
            WindowEvent::WindowScaleFactorChanged(e) if e.window == primary => {
                self.active = false
            },
            WindowEvent::MouseButtonInput(e)
                if e.window == primary
                    && e.state.is_pressed()
                    && matches!(
                        e.button,
                        MouseButton::Left | MouseButton::Right
                    ) =>
            {
                return match panel.pointed(self.position?) {
                    Pointed::Slot(slot) => {
                        let address = kind.address(slot)?;
                        Some(if address == ContainerSlot::CraftingOutput {
                            ContainerOp::Craft { all: shift }
                        } else if shift {
                            ContainerOp::QuickMove(address)
                        } else if e.button == MouseButton::Right {
                            ContainerOp::Half(address)
                        } else {
                            ContainerOp::Click(address)
                        })
                    },
                    Pointed::Outside => Some(ContainerOp::DropCarried {
                        all: e.button == MouseButton::Left,
                    }),
                    Pointed::Frame => None,
                };
            },
            _ => {},
        }
        None
    }

    /// Applies a pointer event immediately so later inputs in the same frame see its effects.
    /// Returns how much of the carried stack a click released beyond the panel throws.
    pub(super) fn read(
        &mut self,
        event: &WindowEvent,
        (primary, window): (Entity, &Window),
        panel: &InventoryPanel<'_, '_>,
        storage: &mut MenuStorage<'_>,
        shift: bool,
    ) -> Option<TransferAmount> {
        if !self.active {
            return None;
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
            },
            WindowEvent::CursorMoved(e) if e.window == primary => {
                self.position = Some(e.position);
                // Only a held gesture acts on the slots it enters; a press sets where it starts.
                if !self.mouse.is_idle() {
                    let slot = panel.cell(e.position).map(|(_, slot)| slot);
                    storage.act(|menu| self.mouse.moved(menu, slot, shift));
                }
            },
            WindowEvent::CursorLeft(e) if e.window == primary => {
                self.cancel(None);
            },
            WindowEvent::MouseButtonInput(e) if e.window == primary => {
                let button = match e.button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    _ => return None,
                };
                let position = self.position?;
                let pointed = panel.pointed(position);
                tracing::trace!(
                    "menu button {:?} {:?} at {} over {:?}",
                    e.button,
                    e.state,
                    position,
                    pointed
                );
                let at = panel.time.elapsed();
                return storage.act(|menu| {
                    if e.state.is_pressed() {
                        self.mouse.press(menu, button, pointed, shift, at);
                        None
                    } else {
                        self.mouse.release(menu, button, pointed, shift)
                    }
                });
            },
            _ => {},
        }
        None
    }
}
