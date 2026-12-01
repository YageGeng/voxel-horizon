//! Normalizes native window input and direct Bevy input used by headless clients.
use crate::HotbarSelection;
use bevy::ecs::system::SystemParam;
use bevy::input::{ButtonState, mouse::MouseWheel};
use bevy::prelude::*;
use bevy::window::WindowEvent;

/// An inventory action at its original position in the window event stream.
pub(super) enum InventoryEvent<'a> {
    Focus(bool),
    Key(KeyCode, ButtonState),
    Select(HotbarSelection),
    Scroll(&'a MouseWheel),
    Capture,
    Pointer(&'a WindowEvent),
}

/// Native events supply chronology; injected controls without a native counterpart follow the batch.
#[derive(SystemParam)]
pub(crate) struct DeviceInput<'w, 's> {
    pub(super) keys: Res<'w, ButtonInput<KeyCode>>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    pub(super) wheel: MessageReader<'w, 's, MouseWheel>,
}

impl DeviceInput<'_, '_> {
    /// Visits each primary-window action once and preserves direct hotbar input in headless runs.
    pub(super) fn visit(
        &mut self,
        events: &mut MessageReader<'_, '_, WindowEvent>,
        window: Entity,
        gameplay: bool,
        mut dispatch: impl FnMut(InventoryEvent<'_>),
    ) {
        let mut digit = self
            .keys
            .get_just_pressed()
            .filter_map(|key| HotbarSelection::try_from(*key).ok())
            .min_by_key(|slot| slot.index());
        let mut escape = self.keys.just_pressed(KeyCode::Escape);
        let mut left = self.mouse.just_pressed(MouseButton::Left);
        let mut native_wheel = false;
        for event in events.read() {
            match event {
                WindowEvent::KeyboardInput(e) => {
                    if e.repeat {
                        continue;
                    }
                    if e.state.is_pressed() {
                        if let Ok(slot) = HotbarSelection::try_from(e.key_code)
                        {
                            if digit == Some(slot) {
                                digit = None;
                            }
                            if e.window == window {
                                dispatch(InventoryEvent::Select(slot));
                            }
                            continue;
                        }
                        if e.key_code == KeyCode::Escape {
                            escape = false;
                        }
                    }
                    if e.window == window {
                        dispatch(InventoryEvent::Key(e.key_code, e.state));
                    }
                }
                WindowEvent::MouseWheel(e) => {
                    native_wheel = true;
                    if e.window == window {
                        dispatch(InventoryEvent::Scroll(e));
                    }
                }
                WindowEvent::MouseButtonInput(e) if gameplay => {
                    if e.button == MouseButton::Left && e.state.is_pressed() {
                        left = false;
                        if e.window == window {
                            dispatch(InventoryEvent::Capture);
                        }
                    }
                }
                WindowEvent::WindowFocused(e) if e.window == window => {
                    dispatch(InventoryEvent::Focus(e.focused))
                }
                WindowEvent::KeyboardFocusLost(_) => {
                    dispatch(InventoryEvent::Focus(false))
                }
                _ if !gameplay => dispatch(InventoryEvent::Pointer(event)),
                _ => {}
            }
        }
        if gameplay {
            if let Some(slot) = digit {
                dispatch(InventoryEvent::Select(slot));
            }
            if escape {
                dispatch(InventoryEvent::Key(
                    KeyCode::Escape,
                    ButtonState::Pressed,
                ));
            }
            if left {
                dispatch(InventoryEvent::Capture);
            }
        }
        if gameplay && !native_wheel {
            for e in self.wheel.read() {
                if e.window == window {
                    dispatch(InventoryEvent::Scroll(e));
                }
            }
        } else {
            self.wheel.clear();
        }
    }
}
