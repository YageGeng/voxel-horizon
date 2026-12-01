//! Routes ordered input to the captured hotbar or to the visible inventory grid.
use super::{
    CloseInventory, MenuStorage, Slot,
    device::{DeviceInput, InventoryEvent, ThrowShortcut},
    player::InventoryPlayer,
    pointer::InventoryPanel,
};
use crate::{CameraMode, Inventory, hud::HotbarControls, input::CursorCapture};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow, WindowEvent};
use voxel_assets::GameState;
use voxel_world::Chests;

/// Ordered input and the primary window to which its events belong.
#[derive(SystemParam)]
pub(crate) struct InputWindow<'w, 's> {
    primary: Query<
        'w,
        's,
        (Entity, &'static Window, &'static CursorOptions),
        With<PrimaryWindow>,
    >,
    events: MessageReader<'w, 's, WindowEvent>,
    capture: MessageWriter<'w, CursorCapture>,
}

impl InputWindow<'_, '_> {
    /// Replays one frame against the slot, window capture and pointer gesture at each event.
    fn dispatch(
        &mut self,
        input: &mut InventoryInput<'_, '_>,
        panel: &mut InventoryPanel<'_, '_>,
        device: &mut DeviceInput<'_, '_>,
        scene: &mut InventoryScene<'_, '_>,
    ) {
        let gameplay = panel.gameplay();
        let primary = self.primary.single().ok();
        let id = primary.map_or(Entity::PLACEHOLDER, |(id, _, _)| id);
        let mut focused = primary.is_none_or(|(_, w, _)| w.focused);
        let mut grab =
            primary.map_or(CursorGrabMode::None, |(_, _, c)| c.grab_mode);
        let mut batch =
            primary.map(|(_, w, _)| panel.begin(w)).unwrap_or_default();
        let mut selected_by_digit = false;
        let player_view = *scene.mode == CameraMode::Player;
        let chest_id = panel.chest();
        let chest = chest_id.and_then(|id| {
            input
                .chests
                .reborrow()
                .filter_map_unchanged(|chests| chests.get_mut(id))
        });
        // A same-cell replacement must invalidate every event queued for the old instance.
        if let Some(id) = chest_id
            && (chest.is_none()
                || !player_view
                || !scene.player.as_ref().is_some_and(|p| p.can_reach(id)))
        {
            // Discarding the queue must still observe any physical Ctrl release in this frame.
            *input.shortcut = ThrowShortcut::from(&*device.keys);
            self.events.clear();
            device.wheel.clear();
            input.commands.trigger(CloseInventory);
            return;
        }
        let mut storage = MenuStorage {
            player: input.bag.reborrow(),
            chest,
        };
        device.visit(&mut self.events, id, gameplay, |event| match event {
            InventoryEvent::Focus(active) => {
                focused = active;
                *input.shortcut = ThrowShortcut::default();
                batch.cancel(None);
            }
            _ if !focused => {}
            InventoryEvent::Key(key, state) => {
                if gameplay && key == KeyCode::Escape && state.is_pressed() {
                    grab = CursorGrabMode::None;
                }
                if let Some(amount) = input.shortcut.read(key, state)
                    && player_view
                    && primary.is_some()
                    && let Some(player) = &mut scene.player
                {
                    let slot = if gameplay && grab != CursorGrabMode::None {
                        Some(Slot::Player(input.hotbar.selection.index()))
                    } else {
                        batch.hovered(panel)
                    };
                    if let Some(slot) = slot {
                        player.launch(&mut storage, slot, amount);
                    }
                }
            }
            InventoryEvent::Select(slot) if gameplay => {
                selected_by_digit = true;
                input.hotbar.select(slot);
            }
            // Number selection wins over later wheel motion in the same batch.
            InventoryEvent::Scroll(wheel) if gameplay && !selected_by_digit => {
                input.hotbar.scroll(wheel)
            }
            InventoryEvent::Capture
                if gameplay && grab == CursorGrabMode::None =>
            {
                grab = CursorGrabMode::Locked
            }
            InventoryEvent::Pointer(event) => {
                if let Some((_, w, _)) = primary {
                    batch.read(event, id, w, panel, &mut storage);
                }
            }
            _ => {}
        });
        if let Some((_, _, cursor)) = primary
            && grab != cursor.grab_mode
        {
            self.capture.write(CursorCapture {
                window: id,
                mode: grab,
            });
        }
        panel.finish(batch, &storage);
        if !gameplay {
            *input.hotbar.remainder = 0.;
        }
    }
}

/// Terrain and the physical player become available once world loading has completed.
#[derive(SystemParam)]
pub(crate) struct InventoryScene<'w, 's> {
    state: Res<'w, State<GameState>>,
    mode: Res<'w, CameraMode>,
    player: Option<InventoryPlayer<'w, 's>>,
}

/// The hotbar and panel share possessions and track the same physical Ctrl keys.
#[derive(SystemParam)]
pub(crate) struct InventoryInput<'w, 's> {
    bag: ResMut<'w, Inventory>,
    chests: ResMut<'w, Chests>,
    commands: Commands<'w, 's>,
    hotbar: HotbarControls<'w, 's>,
    shortcut: Local<'s, ThrowShortcut>,
}

impl InventoryInput<'_, '_> {
    /// Reads Ctrl through loading, and consumes each gameplay action at its place in the window stream.
    pub(crate) fn organize(
        mut input: InventoryInput<'_, '_>,
        mut panel: InventoryPanel<'_, '_>,
        mut window: InputWindow<'_, '_>,
        mut device: DeviceInput<'_, '_>,
        mut scene: InventoryScene<'_, '_>,
    ) {
        if *scene.state.get() != GameState::InGame {
            // Loading may outlast the window message buffers. Keep the held keys,
            // and consume actions here so they cannot spill into the next world.
            *input.shortcut = ThrowShortcut::from(&*device.keys);
            window.events.clear();
            device.wheel.clear();
            *input.hotbar.remainder = 0.;
            return;
        }
        window.dispatch(&mut input, &mut panel, &mut device, &mut scene);
    }
}
