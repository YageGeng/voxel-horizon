//! Inventory focus owns the cursor until the player returns to the world.
mod device;
mod gesture;
mod input;
mod pointer;

use crate::hud::InventoryHud;
use crate::{CameraMode, Inventory, ItemStack, MoveIntent};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use gesture::Gesture;
pub(crate) use input::InventoryInput;
pub(crate) use pointer::InventoryPointer;

/// State used only while the inventory is visible.
struct OpenInventory {
    panel: Entity,
    cursor: Option<(CursorGrabMode, bool)>,
    gesture: Gesture,
}

/// Separates UI input from world input, including the frame on which focus changes.
#[derive(Resource, Default)]
pub(crate) struct InventoryMenu {
    open: Option<OpenInventory>,
    switched: bool,
}

impl InventoryMenu {
    /// Reports whether the panel owns the pointer.
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Allows gameplay only after the transition back into the world has finished.
    pub(crate) fn accepts_game_input(&self) -> bool {
        self.open.is_none() && !self.switched
    }

    /// Supplies a Bevy run condition shared by world mouse and movement systems.
    pub(crate) fn gameplay(menu: Res<'_, Self>) -> bool {
        menu.accepts_game_input()
    }

    /// The marked source stack stays in the inventory until its destination is chosen.
    pub(crate) fn source(&self) -> Option<usize> {
        self.open.as_ref()?.gesture.source().map(|s| s.index)
    }

    /// Provides the read-only item shown under the pointer during an active drag.
    pub(crate) fn dragged(&self) -> Option<(usize, ItemStack)> {
        match self.open.as_ref()?.gesture {
            Gesture::Dragging(source) => Some((source.index, source.stack)),
            _ => None,
        }
    }

    /// E toggles the panel and Escape closes it before fixed-step player movement runs.
    pub(crate) fn toggle(
        mut commands: Commands<'_, '_>,
        keys: Res<'_, ButtonInput<KeyCode>>,
        mode: Res<'_, CameraMode>,
        mut menu: ResMut<'_, Self>,
        mut cursor: Query<'_, '_, &mut CursorOptions, With<PrimaryWindow>>,
        mut players: Query<'_, '_, &mut MoveIntent>,
    ) {
        if menu.switched {
            menu.switched = false;
        }
        if *mode != CameraMode::Player
            || !(keys.just_pressed(KeyCode::KeyE)
                || menu.open.is_some() && keys.just_pressed(KeyCode::Escape))
        {
            return;
        }
        menu.switched = true;
        if let Some(open) = menu.open.take() {
            open.restore(&mut cursor);
            commands.entity(open.panel).despawn();
            tracing::debug!("closed survival inventory");
        } else {
            let previous = cursor.single_mut().ok().map(|mut c| {
                let previous = (c.grab_mode, c.visible);
                c.grab_mode = CursorGrabMode::None;
                c.visible = true;
                previous
            });
            for mut intent in &mut players {
                *intent = MoveIntent::default();
            }
            menu.open = Some(OpenInventory {
                panel: InventoryHud::panel(&mut commands),
                cursor: previous,
                gesture: Gesture::Idle,
            });
            tracing::debug!("opened survival inventory");
        }
    }

    /// Restores cursor ownership and clears player possessions when leaving this game.
    pub(crate) fn leave(
        mut menu: ResMut<'_, Self>,
        mut cursor: Query<'_, '_, &mut CursorOptions, With<PrimaryWindow>>,
        mut inventory: ResMut<'_, Inventory>,
        mut selected: ResMut<'_, crate::HotbarSelection>,
    ) {
        if let Some(open) = menu.open.take() {
            open.restore(&mut cursor);
        }
        *menu = Self::default();
        *inventory = Inventory::default();
        *selected = crate::HotbarSelection::default();
    }
}

impl OpenInventory {
    /// Returns the primary cursor to the exact mode and visibility it had before E.
    fn restore(
        &self,
        cursor: &mut Query<'_, '_, &mut CursorOptions, With<PrimaryWindow>>,
    ) {
        if let Some((mode, visible)) = self.cursor
            && let Ok(mut c) = cursor.single_mut()
        {
            c.grab_mode = mode;
            c.visible = visible;
        }
    }
}
