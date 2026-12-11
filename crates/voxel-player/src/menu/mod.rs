//! Inventory focus owns the cursor until the player returns to the world.
mod device;
mod gesture;
mod input;

mod player;
mod pointer;
mod storage;

use crate::hud::InventoryHud;
use crate::{CameraMode, Inventory, ItemStack, LocalPlayer, MoveIntent};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use gesture::MenuMouse;
pub(crate) use input::InventoryInput;
use player::InventoryPlayer;
pub(crate) use pointer::{InventoryPanel, InventoryPointer};
pub(crate) use storage::{BlockStores, MenuStorage, Slot, SlotStores};
use voxel_block::{BlockId, BlockRegistry};
pub(crate) use voxel_inventory::MenuLayout;
use voxel_inventory::{SpreadPlan, TransferAmount};
use voxel_ui::{CloseScreen, SettingsPage, SettingsPanel, ShaderPanel};
use voxel_world::{BlockEntityId, WorldSave};

/// The block a menu was opened from, which must stay in place and within reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuBlock {
    /// A chest, by the identity of its storage.
    Chest(BlockEntityId),
    /// A furnace, by the identity of its storage.
    Furnace(BlockEntityId),
    /// A crafting table at this cell; it stores nothing.
    CraftingTable(IVec3),
}

impl MenuBlock {
    /// The cell the block stands in.
    pub(crate) fn cell(self) -> IVec3 {
        match self {
            Self::Chest(id) | Self::Furnace(id) => id.cell(),
            Self::CraftingTable(cell) => cell,
        }
    }

    /// Whether `state` is still a block that opens this menu, like vanilla `stillValid`.
    pub(crate) fn opened_by(
        self,
        registry: &BlockRegistry,
        state: BlockId,
    ) -> bool {
        match self {
            Self::Chest(_) => registry.is_chest(state),
            Self::Furnace(_) => registry.is_furnace(state),
            Self::CraftingTable(_) => registry.is_crafting_table(state),
        }
    }

    /// Whether the menu shows a container stored for this block, which must still exist.
    pub(crate) const fn stores(self) -> bool {
        !matches!(self, Self::CraftingTable(_))
    }
}

/// Opens the menu of the block a right click used.
#[derive(Event)]
pub(crate) struct OpenBlockMenu(pub(crate) MenuBlock);

/// Reliable menu intents consumed by a remote session.
#[derive(Message, Clone, Copy, Debug)]
pub enum RemoteContainerAction {
    Open { cell: IVec3 },
    OpenInventory,
    Action { op: voxel_inventory::ContainerOp },
    Close,
}

/// A server-confirmed screen transition. Closing an acknowledged screen never echoes a request.
#[derive(Event)]
pub enum RemoteMenuScreen {
    Open(Option<MenuBlock>),
    Close,
}

impl RemoteMenuScreen {
    /// Replaces the visible inventory and restores cursor ownership on eviction.
    pub fn apply(
        event: On<'_, '_, Self>,
        mut menu: ResMut<'_, InventoryMenu>,
        mut controls: MenuControls<'_, '_>,
    ) {
        if matches!(menu.screen(), Some(Screen::Inventory(_))) {
            menu.dismiss(&mut controls);
        }
        if let Self::Open(block) = *event {
            // Another modal may have taken focus while the open request was in flight.
            if menu.is_open() {
                controls
                    .commands
                    .write_message(RemoteContainerAction::Close);
            } else {
                menu.open(&mut controls, Screen::Inventory(block));
            }
        }
    }
}

/// Commands and player input needed to open or close a menu.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub struct MenuControls<'w, 's> {
    commands: Commands<'w, 's>,
    cursor: Query<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
    players: Query<'w, 's, &'static mut MoveIntent, With<LocalPlayer>>,
    /// Present while a saved world is played, which settings can leave for the title.
    #[builder(default)]
    save: Option<Res<'w, WorldSave>>,
    // Network worlds can leave even though their save belongs to another World.
    #[builder(default)]
    remote: Option<Res<'w, voxel_world::RemoteWorld>>,
}

/// A screen that takes the pointer away from the world.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    /// The player inventory, beside the menu of the block it was opened from.
    Inventory(Option<MenuBlock>),
    /// Player preferences, on one of their pages.
    Settings(SettingsPage),
    /// Knapping flint held in both hands.
    Knapping,
    /// A named modal supplied by another plugin, without inventory slots.
    Modal(&'static str),
}

impl Screen {
    /// The menu this screen shows; `None` for a screen without slots.
    const fn layout(self) -> Option<&'static MenuLayout> {
        match self {
            Self::Inventory(None) => Some(&MenuLayout::INVENTORY),
            Self::Inventory(Some(MenuBlock::Chest(_))) => {
                Some(&MenuLayout::CHEST)
            },
            Self::Inventory(Some(MenuBlock::CraftingTable(_))) => {
                Some(&MenuLayout::CRAFTING)
            },
            Self::Inventory(Some(MenuBlock::Furnace(_))) => {
                Some(&MenuLayout::FURNACE)
            },
            Self::Settings(_) | Self::Knapping | Self::Modal(_) => None,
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
pub struct InventoryMenu {
    open: Option<OpenInventory>,
    switched: bool,
}

impl InventoryMenu {
    /// Reports whether the panel owns the pointer.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Allows gameplay only after the transition back into the world has finished.
    pub fn accepts_game_input(&self) -> bool {
        self.open.is_none() && !self.switched
    }

    /// Supplies a Bevy run condition shared by world mouse and movement systems.
    pub fn gameplay(menu: Res<'_, Self>) -> bool {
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

    /// The block whose menu is open.
    pub(crate) fn block(&self) -> Option<MenuBlock> {
        match self.open.as_ref()?.screen {
            Screen::Inventory(block) => block,
            Screen::Settings(_) | Screen::Knapping | Screen::Modal(_) => None,
        }
    }

    /// A player can leave a block's menu by switching to the spectator camera.
    pub(crate) fn allows_camera_switch(menu: Res<'_, Self>) -> bool {
        menu.accepts_game_input() || menu.block().is_some()
    }

    /// Whether the knapping screen is open.
    pub(crate) fn knapping(&self) -> bool {
        self.screen() == Some(Screen::Knapping)
    }

    /// The screen open, if any.
    pub fn screen(&self) -> Option<Screen> {
        self.open.as_ref().map(|open| open.screen)
    }

    /// Opens the knapping screen around `panel`, which the knapping module built.
    pub(crate) fn open_knapping(
        &mut self,
        controls: &mut MenuControls<'_, '_>,
        panel: Entity,
    ) {
        self.open_with(controls, Screen::Knapping, panel);
    }

    /// Opens a panel and takes ownership of the pointer exactly once.
    fn open(&mut self, controls: &mut MenuControls<'_, '_>, screen: Screen) {
        if self.open.is_some() {
            return;
        }
        let panel = Self::spawn_panel(controls, screen);
        self.open_with(controls, screen, panel);
    }

    /// Builds the panel `screen` shows.
    fn spawn_panel(
        controls: &mut MenuControls<'_, '_>,
        screen: Screen,
    ) -> Entity {
        match (screen, screen.layout()) {
            (_, Some(layout)) => {
                InventoryHud::panel(&mut controls.commands, layout)
            },
            (Screen::Settings(SettingsPage::Shaders), None) => {
                ShaderPanel::spawn(&mut controls.commands)
            },
            (_, None) => SettingsPanel::spawn(
                &mut controls.commands,
                controls.save.is_some() || controls.remote.is_some(),
            ),
        }
    }

    /// Turns the open settings screen to another page, keeping the pointer and the cursor
    /// state the screen will restore when it closes.
    pub(crate) fn turn_page(
        event: On<'_, '_, SettingsPage>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        let screen = Screen::Settings(*event);
        let Some(open) = menu.open.as_mut() else {
            return;
        };
        if !matches!(open.screen, Screen::Settings(_)) || open.screen == screen
        {
            return;
        }
        controls.commands.entity(open.panel).despawn();
        open.panel = Self::spawn_panel(&mut controls, screen);
        tracing::debug!(
            "settings turned from {:?} to {:?}",
            open.screen,
            screen
        );
        open.screen = screen;
    }

    /// Shows `screen` built as `panel` and takes the pointer from the world; a screen
    /// already open keeps it, and `panel` is dropped.
    pub fn open_with(
        &mut self,
        controls: &mut MenuControls<'_, '_>,
        screen: Screen,
        panel: Entity,
    ) {
        if self.open.is_some() {
            controls.commands.entity(panel).despawn();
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
                .panel(panel)
                .screen(screen)
                .cursor(cursor)
                .build(),
        );
        self.switched = true;
        tracing::debug!("opened {:?}", screen);
    }

    /// Releases the pointer and discards the unfinished gesture with its panel; the carried
    /// stack and the crafting grid go back to the bag in `Self::return_loose`.
    pub fn close(&mut self, controls: &mut MenuControls<'_, '_>) {
        if controls.remote.is_some()
            && matches!(self.screen(), Some(Screen::Inventory(_)))
        {
            controls
                .commands
                .write_message(RemoteContainerAction::Close);
        }
        // Closing the remote flake requests settlement exactly once, at the input edge.
        if controls.remote.is_some() && self.knapping() {
            controls
                .commands
                .write_message(crate::RemoteKnappingAction::Cancel);
        }
        self.dismiss(controls);
    }

    /// Removes the panel without sending a network intent when applying a server reply.
    pub(crate) fn dismiss(&mut self, controls: &mut MenuControls<'_, '_>) {
        if let Some(open) = self.open.take() {
            open.restore(&mut controls.cursor);
            controls.commands.entity(open.panel).despawn();
            self.switched = true;
            tracing::debug!("closed {:?}", open.screen);
        }
    }

    /// Opens the menu of the block the completed world interaction used.
    pub(crate) fn open_block(
        event: On<'_, '_, OpenBlockMenu>,
        mut menu: ResMut<'_, Self>,
        mut controls: MenuControls<'_, '_>,
    ) {
        menu.open(&mut controls, Screen::Inventory(Some(event.0)));
    }

    /// Handles close requests from the open panel or an invalidated world session.
    pub(crate) fn close_screen(
        _: On<'_, '_, CloseScreen>,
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
            // The shader page steps back to the main settings first.
            Some(Screen::Settings(SettingsPage::Shaders)) if escape => {
                controls.commands.trigger(SettingsPage::Main);
            },
            Some(
                Screen::Settings(SettingsPage::Main)
                | Screen::Knapping
                | Screen::Modal(_),
            ) if escape => {
                menu.close(&mut controls);
            },
            Some(Screen::Inventory(_)) if escape || inventory => {
                menu.close(&mut controls);
            },
            None if inventory && controls.remote.is_some() => {
                controls
                    .commands
                    .write_message(RemoteContainerAction::OpenInventory);
            },
            None if inventory => {
                menu.open(&mut controls, Screen::Inventory(None))
            },
            None if escape => {
                menu.open(&mut controls, Screen::Settings(SettingsPage::Main));
            },
            _ => {},
        }
    }

    /// Restores cursor ownership when leaving this game.
    pub(crate) fn leave(
        mut menu: ResMut<'_, Self>,
        mut cursor: Query<'_, '_, &mut CursorOptions, With<PrimaryWindow>>,
    ) {
        if let Some(open) = menu.open.take() {
            open.restore(&mut cursor);
        }
        *menu = Self::default();
    }

    /// Puts what a closed menu left outside the bag, the carried stack and the crafting
    /// grid's, back into it, like vanilla `clearContainer`: what does not fit is thrown, and
    /// what cannot be thrown from here stays for the next frame.
    pub(crate) fn return_loose(
        menu: Res<'_, Self>,
        mut bag: Single<'_, '_, &mut Inventory, With<LocalPlayer>>,
        mut player: InventoryPlayer<'_, '_>,
    ) {
        let loose = bag.carried.is_some()
            || bag.crafting.as_ref().iter().any(Option::is_some);
        if !loose || menu.layout().is_some() {
            return;
        }
        // A full bag against a wall keeps the stacks loose and retries every frame, so the
        // inventory is marked changed only once something actually moves.
        let inventory = bag.bypass_change_detection();
        // Up to a stack per grid cell plus the carried one: more than a `u8` holds.
        let mut returned = 0u32;
        let mut put_away = |held: ItemStack| {
            let rest = held
                .with_count(
                    inventory.slots.insert_within(Inventory::STORAGE, held),
                )
                .filter(|rest| !player.throw(*rest));
            returned +=
                u32::from(held.count - rest.map_or(0, |rest| rest.count));
            rest
        };
        if let Some(held) = inventory.carried {
            inventory.carried = put_away(held);
        }
        for cell in 0..Inventory::CRAFTING {
            let Some(held) =
                inventory.crafting.take(cell, TransferAmount::Stack)
            else {
                continue;
            };
            let rest = put_away(held);
            // The grid had room for the stack a moment ago.
            if let Some(rest) = rest {
                inventory.crafting.insert(rest);
            }
        }
        if returned > 0 {
            bag.set_changed();
            tracing::debug!("returned {} items from a closed menu", returned);
        }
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
