//! Inventory focus owns the cursor until the player returns to the world.
mod device;
mod gesture;
mod input;
mod layout;
mod player;
mod pointer;
mod storage;

use crate::hud::InventoryHud;
use crate::settings::SettingsPanel;
use crate::{CameraMode, Inventory, MoveIntent};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use gesture::MenuMouse;
pub(crate) use input::InventoryInput;
pub(crate) use layout::MenuLayout;
use player::InventoryPlayer;
pub(crate) use pointer::{InventoryPanel, InventoryPointer};
pub(crate) use storage::{MenuStorage, Slot};
use voxel_inventory::SpreadPlan;
use voxel_world::{ChestId, WorldSave};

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
    /// Present while a saved world is played, which settings can leave for the title.
    save: Option<Res<'w, WorldSave>>,
}

/// A screen that takes the pointer away from the world.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Screen {
    /// The player inventory, beside the chest it was opened from.
    Inventory(Option<ChestId>),
    /// Player preferences.
    Settings,
}

impl Screen {
    /// The menu this screen shows; `None` for a screen without slots.
    const fn layout(self) -> Option<&'static MenuLayout> {
        match self {
            Self::Inventory(None) => Some(&MenuLayout::INVENTORY),
            Self::Inventory(Some(_)) => Some(&MenuLayout::CHEST),
            Self::Settings => None,
        }
    }
}

/// State used only while a menu screen is visible.
#[derive(typed_builder::TypedBuilder)]
struct OpenInventory {
    screen: Screen,
    panel: Entity,
    #[builder(default)]
    cursor: Option<(CursorGrabMode, bool)>,
    #[builder(default)]
    mouse: MenuMouse,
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

    /// The open menu's layout; `None` when no screen with slots is open.
    pub(crate) fn layout(&self) -> Option<&'static MenuLayout> {
        self.open.as_ref()?.screen.layout()
    }

    /// The planned split while a left drag spreads the carried stack over slots.
    pub(crate) fn spread(&self) -> Option<&SpreadPlan> {
        self.open.as_ref()?.mouse.plan()
    }

    /// Returns the world instance this menu currently owns.
    pub(crate) fn chest(&self) -> Option<ChestId> {
        match self.open.as_ref()?.screen {
            Screen::Inventory(chest) => chest,
            Screen::Settings => None,
        }
    }

    /// A player can leave a chest by switching to the spectator camera.
    pub(crate) fn allows_camera_switch(menu: Res<'_, Self>) -> bool {
        menu.accepts_game_input() || menu.chest().is_some()
    }

    /// Opens a panel and takes ownership of the pointer exactly once.
    fn open(&mut self, controls: &mut MenuControls<'_, '_>, screen: Screen) {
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
        let panel = match screen.layout() {
            Some(layout) => InventoryHud::panel(&mut controls.commands, layout),
            None => SettingsPanel::spawn(
                &mut controls.commands,
                controls.save.is_some(),
            ),
        };
        self.open = Some(
            OpenInventory::builder()
                .panel(panel)
                .screen(screen)
                .cursor(cursor)
                .build(),
        );
        self.switched = true;
        tracing::debug!("opened {:?}", screen);
    }

    /// Releases the pointer and discards the unfinished gesture with its panel; the carried
    /// stack goes back to the bag in [`Self::return_carried`].
    pub(crate) fn close(&mut self, controls: &mut MenuControls<'_, '_>) {
        if let Some(open) = self.open.take() {
            open.restore(&mut controls.cursor);
            controls.commands.entity(open.panel).despawn();
            self.switched = true;
            tracing::debug!("closed {:?}", open.screen);
        }
    }

    /// Opens the chest identified by the completed world interaction.
    pub(crate) fn open_chest(
        event: On<'_, '_, OpenChest>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        menu.open(&mut controls, Screen::Inventory(Some(event.0)));
    }

    /// Invalidated world sessions consume the rest of the frame just like an explicit close.
    pub(crate) fn invalidated(
        _: On<'_, '_, CloseInventory>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        menu.close(&mut controls);
    }

    /// E toggles the inventory and Escape the settings; either key closes the inventory.
    /// Runs before fixed-step player movement.
    pub(crate) fn toggle(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mode: Res<'_, CameraMode>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        if menu.switched {
            menu.switched = false;
        }
        if *mode != CameraMode::Player {
            return;
        }
        let escape = keys.just_pressed(KeyCode::Escape);
        let inventory = keys.just_pressed(KeyCode::KeyE);
        match menu.open.as_ref().map(|open| open.screen) {
            Some(Screen::Settings) if escape => menu.close(&mut controls),
            Some(Screen::Inventory(_)) if escape || inventory => {
                menu.close(&mut controls);
            }
            None if inventory => {
                menu.open(&mut controls, Screen::Inventory(None))
            }
            None if escape => menu.open(&mut controls, Screen::Settings),
            _ => {}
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

    /// Puts the stack still carried after its menu closed back into the bag, like Java's
    /// `clearContainer`: what does not fit is thrown, and what cannot be thrown from here stays
    /// carried for the next frame.
    pub(crate) fn return_carried(
        menu: Res<'_, Self>,
        mut bag: ResMut<'_, Inventory>,
        mut player: InventoryPlayer<'_, '_>,
    ) {
        let Some(held) = bag.carried.filter(|_| menu.layout().is_none()) else {
            return;
        };
        // A full bag against a wall keeps the stack carried and retries every frame, so the
        // inventory is marked changed only once something actually moves.
        let inventory = bag.bypass_change_detection();
        let rest = held.with_count(inventory.slots.insert(held));
        let carried = rest.filter(|stack| !player.throw(*stack));
        if carried == Some(held) {
            return;
        }
        inventory.carried = carried;
        bag.set_changed();
        tracing::debug!(
            "returned {} of item {} from a closed menu, {} still carried",
            held.count,
            held.item.id(),
            carried.map_or(0, |stack| stack.count)
        );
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
