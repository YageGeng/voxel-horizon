//! Routes ordered input to the captured hotbar or to the visible inventory grid.
use super::{
    BlockStores, MenuStorage,
    device::{DeviceInput, InventoryEvent, Modifiers},
    player::InventoryPlayer,
    pointer::InventoryPanel,
};
use crate::{CameraMode, Inventory, hud::HotbarControls, input::CursorCapture};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow, WindowEvent};
use voxel_assets::Recipes;
use voxel_state::GameState;
use voxel_ui::CloseScreen;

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
    /// Replays one frame against the hotbar, window capture and open menu at each event.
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
        let block = panel.block();
        let slots = block.and_then(|block| input.blocks.slots(block));
        // A same-cell replacement must invalidate every event queued for the old instance.
        if let Some(block) = block
            && (block.stores() && slots.is_none()
                || !player_view
                || !scene.player.as_ref().is_some_and(|p| p.can_reach(block)))
        {
            tracing::debug!(
                "closing the menu of {:?}, no longer usable",
                block
            );
            // Discarding the queue must still observe any physical modifier release in this frame.
            *input.modifiers = Modifiers::from(&*device.keys);
            self.events.clear();
            device.wheel.clear();
            input.commands.trigger(CloseScreen);
            return;
        }
        let mut storage = MenuStorage {
            layout: panel.layout(),
            player: input.bag.reborrow(),
            block: slots,
            recipes: input.recipes.as_deref().map(|recipes| &recipes.0),
        };
        device.visit(&mut self.events, id, gameplay, |event| match event {
            InventoryEvent::Focus(active) => {
                focused = active;
                *input.modifiers = Modifiers::default();
                batch.cancel(None);
            },
            _ if !focused => {},
            InventoryEvent::Key(key, state) => {
                if gameplay && key == KeyCode::Escape && state.is_pressed() {
                    grab = CursorGrabMode::None;
                }
                let amount = input.modifiers.read(key, state);
                // Screens without an off-hand cell, such as a chest's, ignore F.
                let offhand = (key == KeyCode::KeyF && state.is_pressed())
                    .then(|| storage.layout.offhand())
                    .flatten();
                // Q throws from and F swaps with the selected slot in play, or the hovered
                // one in a menu.
                let slot = if !player_view
                    || primary.is_none()
                    || amount.is_none() && offhand.is_none()
                {
                    None
                } else if gameplay && grab != CursorGrabMode::None {
                    storage.layout.hotbar(input.hotbar.selection.index())
                } else {
                    batch.hovered(panel)
                };
                if let Some(slot) = slot {
                    if let Some(amount) = amount
                        && let Some(player) = &mut scene.player
                    {
                        storage
                            .act(|menu| player.throw_from(menu, slot, amount));
                    }
                    if let Some(offhand) = offhand {
                        storage.act(|menu| menu.swap(slot, offhand));
                    }
                }
            },
            InventoryEvent::Select(slot) if gameplay => {
                selected_by_digit = true;
                input.hotbar.select(slot);
            },
            // Vanilla number keys swap the hovered slot with that hotbar slot.
            InventoryEvent::Select(slot) => {
                if let Some(hovered) = batch.hovered(panel)
                    && let Some(hotbar) = storage.layout.hotbar(slot.index())
                {
                    storage.act(|menu| menu.swap(hovered, hotbar));
                }
            },
            // Number selection wins over later wheel motion in the same batch.
            InventoryEvent::Scroll(wheel) if gameplay && !selected_by_digit => {
                input.hotbar.scroll(wheel)
            },
            // Mouse Tweaks' wheel: each notch down sends one item of the hovered stack across
            // the menu, and each notch up brings one back.
            InventoryEvent::Scroll(wheel) if batch.active => {
                let steps = input.hotbar.steps(wheel);
                if let Some(slot) = batch.hovered(panel) {
                    storage.act(|menu| {
                        // A stack holds at most u8::MAX items, so later notches move nothing.
                        for _ in 0..steps.unsigned_abs().min(u32::from(u8::MAX))
                        {
                            if steps > 0 {
                                menu.push(slot);
                            } else {
                                menu.pull(slot);
                            }
                        }
                    });
                }
            },
            InventoryEvent::Capture
                if gameplay && grab == CursorGrabMode::None =>
            {
                grab = CursorGrabMode::Locked
            },
            InventoryEvent::Pointer(event) => {
                if let Some((_, w, _)) = primary
                    && let Some(amount) = batch.read(
                        event,
                        (id, w),
                        panel,
                        &mut storage,
                        input.modifiers.shift(),
                    )
                    && player_view
                    && let Some(player) = &mut scene.player
                {
                    storage.act(|menu| player.throw_carried(menu, amount));
                }
            },
            _ => {},
        });
        if let Some((_, _, cursor)) = primary
            && grab != cursor.grab_mode
        {
            self.capture.write(CursorCapture {
                window: id,
                mode: grab,
            });
        }
        // Fractional wheel motion carries over between frames within one mode only.
        if !gameplay && !batch.active {
            *input.hotbar.remainder = 0.;
        }
        panel.finish(batch, &mut storage);
    }
}

/// Terrain and the physical player become available once world loading has completed.
#[derive(SystemParam)]
pub(crate) struct InventoryScene<'w, 's> {
    state: Res<'w, State<GameState>>,
    mode: Res<'w, CameraMode>,
    player: Option<InventoryPlayer<'w, 's>>,
}

/// The hotbar and panel share possessions and track the same physical modifier keys.
#[derive(SystemParam)]
pub(crate) struct InventoryInput<'w, 's> {
    bag: ResMut<'w, Inventory>,
    blocks: BlockStores<'w>,
    /// Absent while content loads.
    recipes: Option<Res<'w, Recipes>>,
    commands: Commands<'w, 's>,
    hotbar: HotbarControls<'w, 's>,
    modifiers: Local<'s, Modifiers>,
}

impl InventoryInput<'_, '_> {
    /// Reads modifiers through loading, and consumes each gameplay action at its place in the window stream.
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
            *input.modifiers = Modifiers::from(&*device.keys);
            window.events.clear();
            device.wheel.clear();
            *input.hotbar.remainder = 0.;
            return;
        }
        window.dispatch(&mut input, &mut panel, &mut device, &mut scene);
    }
}
