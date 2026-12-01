//! Inventory focus owns the cursor until the player returns to the world.
mod device;
mod gesture;
mod input;
mod player;
mod pointer;
mod storage;

use crate::hud::InventoryHud;
use crate::{CameraMode, Inventory, ItemStack, MoveIntent};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use gesture::Gesture;
pub(crate) use input::InventoryInput;
pub(crate) use pointer::InventoryPointer;
pub(crate) use storage::{MenuStorage, Slot};
use voxel_world::ChestId;

/// Opens the specific world container consumed by a right click.
#[derive(Event)]
pub(crate) struct OpenChest(pub(crate) ChestId);

/// Closes a session that lost its world block, instance identity or player.
#[derive(Event)]
pub(crate) struct CloseInventory;

#[derive(SystemParam)]
pub(crate) struct MenuControls<'w, 's> {
    commands: Commands<'w, 's>,
    cursor: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
    players: Query<'w, 's, &'static mut MoveIntent>,
}

/// State used only while the inventory is visible.
#[derive(typed_builder::TypedBuilder)]
struct OpenInventory {
    #[builder(default)]
    chest: Option<ChestId>,
    panel: Entity,
    #[builder(default)]
    cursor: Option<(CursorGrabMode, bool)>,
    #[builder(default)]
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
    pub(crate) fn source(&self) -> Option<Slot> {
        self.open.as_ref()?.gesture.source().map(|s| s.slot)
    }

    /// Provides the read-only item shown under the pointer during an active drag.
    pub(crate) fn dragged(&self) -> Option<(Slot, ItemStack)> {
        match self.open.as_ref()?.gesture {
            Gesture::Dragging(source) => Some((source.slot, source.stack)),
            _ => None,
        }
    }

    /// Returns the world instance this menu currently owns.
    pub(crate) fn chest(&self) -> Option<ChestId> {
        self.open.as_ref()?.chest
    }

    /// A player can leave a chest by switching to the spectator camera.
    pub(crate) fn allows_camera_switch(menu: Res<'_, Self>) -> bool {
        menu.accepts_game_input() || menu.chest().is_some()
    }

    /// Opens a panel and takes ownership of the pointer exactly once.
    fn open(
        &mut self,
        controls: &mut MenuControls<'_, '_>,
        chest: Option<ChestId>,
    ) {
        if self.open.is_some() {
            return;
        }
        let cursor = controls.cursor.single_mut().ok().map(|mut c| {
            let previous = (c.grab_mode, c.visible);
            c.grab_mode = CursorGrabMode::None;
            c.visible = true;
            previous
        });
        for mut intent in &mut controls.players {
            *intent = MoveIntent::default();
        }
        self.open = Some(
            OpenInventory::builder()
                .panel(InventoryHud::panel(
                    &mut controls.commands,
                    chest.is_some(),
                ))
                .chest(chest)
                .cursor(cursor)
                .build(),
        );
        self.switched = true;
        tracing::debug!("opened inventory, chest {:?}", chest);
    }

    /// Releases the pointer and discards the uncommitted gesture with its panel.
    fn close(&mut self, controls: &mut MenuControls<'_, '_>) {
        if let Some(open) = self.open.take() {
            open.restore(&mut controls.cursor);
            controls.commands.entity(open.panel).despawn();
            self.switched = true;
            tracing::debug!("closed inventory, chest {:?}", open.chest);
        }
    }

    /// Opens the chest identified by the completed world interaction.
    pub(crate) fn open_chest(
        event: On<'_, '_, OpenChest>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        menu.open(&mut controls, Some(event.0));
    }

    /// Invalidated world sessions consume the rest of the frame just like an explicit close.
    pub(crate) fn invalidated(
        _: On<'_, '_, CloseInventory>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        menu.close(&mut controls);
    }

    /// E toggles the panel and Escape closes it before fixed-step player movement runs.
    pub(crate) fn toggle(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mode: Res<'_, CameraMode>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        if menu.switched {
            menu.switched = false;
        }
        if *mode == CameraMode::Player {
            if menu.is_open()
                && (keys.just_pressed(KeyCode::KeyE)
                    || keys.just_pressed(KeyCode::Escape))
            {
                menu.close(&mut controls);
            } else if keys.just_pressed(KeyCode::KeyE) {
                menu.open(&mut controls, None);
            }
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
