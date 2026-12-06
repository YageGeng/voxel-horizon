//! Runs the game, waits for the initial load and saves screenshots:
//! the survival inventory with its crafting grid, player HUD, F3 panel, spectator views and
//! a crafting table's screen.
//!
//! `cargo run -p voxel-game --release --example tour -- <out-dir>`

use std::path::PathBuf;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::ecs::system::SystemParam;
use bevy::input::{
    ButtonState,
    keyboard::{Key, KeyboardInput},
    mouse::MouseButtonInput,
};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy::window::{
    CursorGrabMode, CursorMoved, CursorOptions, PrimaryWindow, WindowEvent,
};
use voxel_assets::{GameState, Items};
use voxel_game::GamePlugin;
use voxel_player::{
    Inventory, InventorySlot, ItemStack, Look, PhysicsPos, Player,
    SpectatorCamera,
};
use voxel_world::{ReadVoxels, StreamingStats, VoxelWorld};

/// Output directory for screenshots.
#[derive(Resource)]
struct OutDir(PathBuf);

/// Runs the tour.
fn main() -> AppExit {
    let out = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    App::new()
        .add_plugins((GamePlugin, FrameTimeDiagnosticsPlugin::default()))
        .insert_resource(OutDir(out))
        .add_systems(
            Update,
            // The world it edits exists only in game.
            TourInfo::advance
                .run_if(in_state(GameState::InGame))
                .before(voxel_player::PlayerSet::Input),
        )
        .run()
}

/// Game state and sample items used by the screenshot tour.
#[derive(SystemParam)]
struct TourInfo<'w, 's> {
    window: Single<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
    cells: Query<'w, 's, (&'static InventorySlot, &'static UiGlobalTransform)>,
    stats: Option<Res<'w, StreamingStats>>,
    out: Res<'w, OutDir>,
    items: Option<Res<'w, Items>>,
    inventory: ResMut<'w, Inventory>,
    diagnostics: Res<'w, DiagnosticsStore>,
    cursor: Single<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
    player: Query<'w, 's, (&'static PhysicsPos, &'static Look), With<Player>>,
    world: VoxelWorld<'w, 's>,
}

impl TourInfo<'_, '_> {
    /// `count` of the shipped item `name`.
    fn stack(&self, name: &str, count: u8) -> Option<ItemStack> {
        let item = self
            .items
            .as_deref()?
            .0
            .by_name(&name.parse().expect("tour item id"))
            .expect("shipped tour item");
        Some(ItemStack::new(item, count))
    }

    /// Stocks only the screenshot scene so both grids demonstrate real stack icons and counts:
    /// six hotbar stacks and three in storage.
    fn stock_inventory(&mut self) {
        let Some(items) = self.items.as_deref() else {
            return;
        };
        self.inventory.slots = [
            ("grass", 12),
            ("stone", 48),
            ("log", 7),
            ("fence", 4),
            ("fence_gate", 1),
            ("sand", 16),
            ("glass", 8),
            ("planks", 32),
            ("lamp", 2),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, count))| {
            let item = items
                .0
                .by_name(&name.parse().expect("tour item id"))
                .expect("shipped tour block");
            let slot = if index < 6 {
                index
            } else {
                Inventory::HOTBAR + index - 6
            };
            (slot, ItemStack::new(item, count))
        })
        .collect();
    }

    /// Puts a crafting table two blocks along the player's view at eye height and captures the
    /// cursor, so the next right click opens the table like a player's.
    fn place_table(&mut self) -> bool {
        let Ok((pos, look)) = self.player.single() else {
            return false;
        };
        let eye = pos.curr + Vec3::Y * Player::EYE_HEIGHT;
        let cell = (eye + look.direction() * 2.).floor().as_ivec3();
        let registry = self.world.registry();
        let Some(table) = registry
            .block_by_name("crafting_table")
            .map(|block| registry.default_state(block))
        else {
            return false;
        };
        self.cursor.grab_mode = CursorGrabMode::Locked;
        match self.world.set_block(cell, table) {
            Ok(_) => true,
            Err(err) => {
                tracing::error!(
                    "tour cannot place a crafting table at {}: {}",
                    cell,
                    err
                );
                false
            }
        }
    }

    /// Puts one of each named item into its cell of the open menu's crafting grid; a closed
    /// menu would return them to the bag.
    fn fill_grid(&mut self, cells: &[(usize, &str)]) {
        self.inventory.crafting = cells
            .iter()
            .filter_map(|&(cell, name)| Some((cell, self.stack(name, 1)?)))
            .collect();
    }

    /// Sends a right-button transition to the world, like a player using a block.
    fn right_click(&self, commands: &mut Commands<'_, '_>, state: ButtonState) {
        let event = MouseButtonInput {
            window: self.window.0,
            state,
            button: MouseButton::Right,
        };
        commands.write_message(event);
        commands.write_message(WindowEvent::from(event));
    }

    /// Sends a native-order pointer move and optional left-button transition to a visible cell.
    fn point_at(
        &mut self,
        commands: &mut Commands<'_, '_>,
        slot: usize,
        button: Option<ButtonState>,
    ) {
        let (_, transform) = self
            .cells
            .iter()
            .find(|(cell, _)| cell.panel_index() == Some(slot))
            .expect("inventory cell is visible");
        let (window, settings) = *self.window;
        if let Some(state) = button {
            tracing::debug!(
                "tour pointer {:?} at {} for {} (window focused: {})",
                state,
                transform.translation,
                slot,
                settings.focused
            );
        }
        commands.write_message(WindowEvent::from(CursorMoved {
            window,
            position: transform.translation / settings.scale_factor(),
            delta: None,
        }));
        if let Some(state) = button {
            let event = MouseButtonInput {
                window,
                state,
                button: MouseButton::Left,
            };
            commands.write_message(event);
            commands.write_message(WindowEvent::from(event));
        }
    }

    /// Steps through the tour once the initial area is meshed.
    fn advance(
        mut commands: Commands<'_, '_>,
        mut info: TourInfo<'_, '_>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut spectator: Query<'_, '_, &mut Transform, With<SpectatorCamera>>,
        mut frames: Local<'_, u32>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if !info.stats.as_ref().is_some_and(|s| s.initial_done) {
            return;
        }
        *frames += 1;
        let shot = |commands: &mut Commands<'_, '_>, name: &str| {
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(info.out.0.join(name)));
        };
        match *frames {
            10 => shot(&mut commands, "empty-hotbar.png"),
            15 => info.stock_inventory(),
            18 => keys.press(KeyCode::Digit3),
            19 => keys.release(KeyCode::Digit3),
            25 => shot(&mut commands, "hotbar.png"),
            30 | 31 | 53 | 54 => {
                commands.write_message(KeyboardInput {
                    key_code: KeyCode::KeyE,
                    logical_key: Key::Character("e".into()),
                    state: if matches!(*frames, 30 | 53) {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    },
                    text: None,
                    repeat: false,
                    window: Entity::PLACEHOLDER,
                });
            }
            35 => info.fill_grid(&[(0, "log")]),
            40 => shot(&mut commands, "inventory.png"),
            41 => info.point_at(
                &mut commands,
                Inventory::HOTBAR,
                Some(ButtonState::Pressed),
            ),
            42 => info.point_at(
                &mut commands,
                Inventory::HOTBAR,
                Some(ButtonState::Released),
            ),
            43 | 44 => info.point_at(&mut commands, 8, None),
            45 => shot(&mut commands, "carrying.png"),
            // Spread the eight glass over three empty hotbar slots: two each, two kept.
            46 => info.point_at(&mut commands, 8, Some(ButtonState::Pressed)),
            47 => info.point_at(&mut commands, 7, None),
            48 => info.point_at(&mut commands, 6, None),
            49 => shot(&mut commands, "spreading.png"),
            50 => info.point_at(&mut commands, 6, Some(ButtonState::Released)),
            51 => {
                // Reject a misleading screenshot if the real window never accepted the gesture.
                if info.inventory.stack(Inventory::HOTBAR).is_some()
                    || !(6..9).all(|slot| {
                        info.inventory
                            .stack(slot)
                            .is_some_and(|stack| stack.count == 2)
                    })
                    || info.inventory.carried.map(|stack| stack.count)
                        != Some(2)
                {
                    tracing::error!(
                        "inventory tour could not spread the glass stack; window focused: {}",
                        info.window.1.focused
                    );
                    exit.write(AppExit::error());
                    return;
                }
                shot(&mut commands, "dropped.png");
            }
            60 => shot(&mut commands, "player.png"),
            70 | 82 => keys.press(KeyCode::F3),
            71 | 83 => keys.release(KeyCode::F3),
            80 => shot(&mut commands, "debug-hud.png"),
            90 => keys.press(KeyCode::F4),
            91 => keys.release(KeyCode::F4),
            95 => {
                for mut t in &mut spectator {
                    t.translation.y += 40.0;
                    t.rotation =
                        Quat::from_euler(EulerRot::YXZ, 0.6, -0.35, 0.0);
                }
            }
            150 => shot(&mut commands, "overview.png"),
            160 => {
                for mut t in &mut spectator {
                    t.rotation = Quat::from_euler(EulerRot::YXZ, 0.6, 0.5, 0.0);
                }
            }
            220 => shot(&mut commands, "sky.png"),
            225 => keys.press(KeyCode::F4),
            226 => keys.release(KeyCode::F4),
            230 => {
                if !info.place_table() {
                    exit.write(AppExit::error());
                }
            }
            234 => info.right_click(&mut commands, ButtonState::Pressed),
            235 => info.right_click(&mut commands, ButtonState::Released),
            // Java's wooden pickaxe pattern.
            238 => info.fill_grid(&[
                (0, "planks"),
                (1, "planks"),
                (2, "planks"),
                (4, "stick"),
                (7, "stick"),
            ]),
            250 => {
                // A closed menu would have returned the grid to the bag by now.
                if info.inventory.crafting.stack(0).is_none() {
                    tracing::error!("tour could not open the crafting table");
                    exit.write(AppExit::error());
                    return;
                }
                shot(&mut commands, "crafting.png");
            }
            260 => {
                let fps = info
                    .diagnostics
                    .get(&FrameTimeDiagnosticsPlugin::FPS)
                    .and_then(bevy::diagnostic::Diagnostic::smoothed);
                tracing::info!("tour finished, smoothed fps {:?}", fps);
                exit.write(AppExit::Success);
            }
            _ => {}
        }
    }
}
