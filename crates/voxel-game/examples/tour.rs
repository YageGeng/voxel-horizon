//! Runs the game, waits for the initial load and saves screenshots:
//! the survival inventory with its crafting grid, player HUD, F3 panel, spectator views, a
//! crafting table, a working furnace and every timber family in the inventory and in a yard.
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
use voxel_assets::Items;
use voxel_block::Face;
use voxel_core::GameState;
use voxel_game::GamePlugin;
use voxel_inventory::{Furnace, FurnaceTimers};
use voxel_player::{
    Inventory, InventorySlot, ItemStack, LocalPlayer, Look, PhysicsPos, Player,
    SpectatorCamera,
};
use voxel_world::{
    BlockEntityId, Furnaces, ReadVoxels, StreamingStats, VoxelWorld,
};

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
        .insert_resource(voxel_render::ShaderProfile::High.options())
        // The sun where the scenery was tuned, so the shots stay comparable.
        .insert_resource(voxel_core::DayTime {
            ticks: voxel_core::DayTime::TUNED,
            advance: false,
        })
        .add_systems(
            Update,
            // The world it edits exists only in game.
            TourInfo::advance
                .run_if(in_state(GameState::InGame))
                .before(voxel_player::PlayerSet::Input),
        )
        .add_systems(
            Update,
            StockFurnace::stock.run_if(resource_exists::<StockFurnace>),
        )
        .run()
}

/// Asks [`StockFurnace::stock`] to stock this furnace; the world's furnaces cannot be
/// borrowed beside [`VoxelWorld`] in the tour's own system.
#[derive(Resource)]
struct StockFurnace(BlockEntityId);

impl StockFurnace {
    /// Fills the furnace with raw iron, coal and some ingots and sets it mid-burn, so its
    /// screen shows the flame and arrow part way.
    fn stock(
        mut commands: Commands<'_, '_>,
        stock: Res<'_, Self>,
        items: Res<'_, Items>,
        mut furnaces: ResMut<'_, Furnaces>,
    ) {
        commands.remove_resource::<Self>();
        let stack = |name: &str, count| {
            let item = items
                .0
                .by_name(&name.parse().expect("tour item id"))
                .expect("shipped tour item");
            ItemStack::new(item, count)
        };
        let Some(furnace) = furnaces.get_mut(stock.0) else {
            tracing::error!("tour lost the furnace it opened");
            return;
        };
        // A new furnace cooks its ingredient already, so the progress survives the next tick.
        *furnace = Furnace::new(
            [
                (Furnace::INGREDIENT, stack("raw_iron", 8)),
                (Furnace::FUEL, stack("coal", 3)),
                (Furnace::RESULT, stack("iron_ingot", 2)),
            ]
            .into_iter()
            .collect(),
            FurnaceTimers::builder()
                .lit_time_remaining(1000)
                .lit_total_time(1600)
                .cooking_time_spent(120)
                .cooking_total_time(200)
                .build(),
        );
    }
}

/// Game state and sample items used by the screenshot tour.
#[derive(SystemParam, typed_builder::TypedBuilder)]
struct TourInfo<'w, 's> {
    window: Single<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
    cells: Query<'w, 's, (&'static InventorySlot, &'static UiGlobalTransform)>,
    ui: Query<'w, 's, &'static mut Visibility, With<Node>>,
    #[builder(default)]
    stats: Option<Res<'w, StreamingStats>>,
    daylight: ResMut<'w, voxel_core::DayTime>,
    lights: Query<'w, 's, (&'static PointLight, &'static GlobalTransform)>,
    out: Res<'w, OutDir>,
    #[builder(default)]
    items: Option<Res<'w, Items>>,
    inventory: Single<'w, 's, &'static mut Inventory, With<LocalPlayer>>,
    diagnostics: Res<'w, DiagnosticsStore>,
    cursor: Single<'w, 's, &'static mut CursorOptions, With<PrimaryWindow>>,
    player: Query<
        'w,
        's,
        (&'static PhysicsPos, &'static mut Look),
        With<LocalPlayer>,
    >,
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
            ("oak_log", 7),
            ("oak_fence", 4),
            ("oak_fence_gate", 1),
            ("sand", 16),
            ("glass", 8),
            ("oak_planks", 32),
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

    const FOREST: &[&str] = &[
        "cherry", "maple", "oak", "chestnut", "birch", "pine", "cedar", "fir",
        "larch",
    ];
    const COAST: &[&str] = &[
        "redwood",
        "frostpine",
        "acacia",
        "baobab",
        "kapok",
        "willow",
        "mangrove",
        "palm",
    ];

    /// Use one column per species. The three rows and the personal crafting
    /// result share the same inventory renderer used by a survival player.
    fn timber(&mut self, species: &[&str], rows: [&str; 3]) {
        let mut slots = Vec::new();
        for (column, name) in species.iter().enumerate() {
            for (row, kind) in rows.into_iter().enumerate() {
                let item = self
                    .stack(&format!("{name}_{kind}"), 1)
                    .expect("timber sample");
                slots.push(((row + 1) * Inventory::HOTBAR + column, item));
            }
        }
        self.inventory.slots = slots.into_iter().collect();
        self.fill_grid(&[(
            0,
            &format!("{}_log", species.first().expect("species")),
        )]);
    }

    /// Lay the inventory samples out in two adjacent stands in the transient
    /// world. Each pair of columns shows bark, end grain, foliage, boards and
    /// joinery. Resolve placement from the item and let normal edits join rails.
    fn timber_yard(&mut self, base: IVec3) -> bool {
        let Some(items) = self.items.as_deref() else {
            tracing::error!(
                "cannot build the sample yard without the item registry"
            );
            return false;
        };
        tracing::info!("building two timber stands near {base}");
        for (names, start) in [(Self::FOREST, 20), (Self::COAST, -4)] {
            for (index, name) in names.iter().enumerate() {
                for column in 0..2 {
                    let at =
                        base + IVec3::Z * (start - 2 * index as i32 - column);
                    let side = if column == 0 { "log" } else { "planks" };
                    let joint =
                        if column == 0 { "fence" } else { "fence_gate" };
                    let face = if column == 0 { Face::Up } else { Face::East };
                    for (x, y, suffix, face) in [
                        (0, 0, "planks", Face::Up),
                        (1, 0, "planks", Face::Up),
                        (2, 0, "planks", Face::Up),
                        (3, 0, "planks", Face::Up),
                        (0, 1, side, Face::Up),
                        (0, 2, "log", face),
                        (0, 3, "leaves", Face::Up),
                        (3, 1, joint, Face::Up),
                    ] {
                        let cell = at + IVec3::new(x, y, 0);
                        let key = format!("{name}_{suffix}");
                        let item =
                            self.stack(&key, 1).expect("sample stack").item;
                        let Some(block) =
                            items.0.get(item).and_then(|def| def.block)
                        else {
                            tracing::error!(
                                "timber item {key} is not placeable"
                            );
                            return false;
                        };
                        let state = block.placement_state(
                            self.world.registry(),
                            face,
                            Vec3::NEG_X,
                        );
                        if let Err(error) = self.world.set_block(cell, state) {
                            tracing::error!(
                                "cannot place {key} at {cell}: {error}"
                            );
                            return false;
                        }
                    }
                }
            }
        }
        tracing::info!("finished placing all timber samples");
        true
    }

    /// The cell two blocks along the player's view at eye height, and that view.
    fn ahead(&self) -> Option<(IVec3, Vec3)> {
        let (pos, look) = self.player.single().ok()?;
        let eye = pos.curr + Vec3::Y * Player::EYE_HEIGHT;
        let cell = (eye + look.direction() * 2.).floor().as_ivec3();
        Some((cell, look.direction()))
    }

    /// Puts the block `name` [`Self::ahead`], facing the player as a placed one would, and
    /// captures the cursor, so the next right click uses it like a player's.
    fn place(&mut self, name: &str) -> bool {
        let Some((cell, look)) = self.ahead() else {
            return false;
        };
        let registry = self.world.registry();
        let Some(state) = registry
            .block_by_name(name)
            .map(|block| registry.placement_state(block, Face::Up, look))
        else {
            return false;
        };
        self.cursor.grab_mode = CursorGrabMode::Locked;
        match self.world.set_block(cell, state) {
            Ok(_) => true,
            Err(err) => {
                tracing::error!(
                    "tour cannot place {} at {}: {}",
                    name,
                    cell,
                    err
                );
                false
            },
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
        if *frames >= 360 {
            for mut visible in &mut info.ui {
                visible.set_if_neq(Visibility::Hidden);
            }
        }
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
            30 | 31 | 53 | 54 | 280 | 281 | 300 | 301 | 354 | 355 => {
                commands.write_message(KeyboardInput {
                    key_code: KeyCode::KeyE,
                    logical_key: Key::Character("e".into()),
                    state: if matches!(*frames, 30 | 53 | 280 | 300 | 354) {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    },
                    text: None,
                    repeat: false,
                    window: Entity::PLACEHOLDER,
                });
            },
            35 => info.fill_grid(&[(0, "oak_log")]),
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
            },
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
            },
            150 => shot(&mut commands, "overview.png"),
            160 => {
                for mut t in &mut spectator {
                    t.rotation = Quat::from_euler(EulerRot::YXZ, 0.6, 0.5, 0.0);
                }
            },
            220 => shot(&mut commands, "sky.png"),
            225 => keys.press(KeyCode::F4),
            226 => keys.release(KeyCode::F4),
            230 => {
                if !info.place("crafting_table") {
                    exit.write(AppExit::error());
                }
            },
            234 => info.right_click(&mut commands, ButtonState::Pressed),
            235 => info.right_click(&mut commands, ButtonState::Released),
            // Vanilla wooden pickaxe pattern.
            238 => info.fill_grid(&[
                (0, "oak_planks"),
                (1, "oak_planks"),
                (2, "oak_planks"),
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
            },
            // Replacing the table closes its menu.
            255 => {
                if !info.place("furnace") {
                    exit.write(AppExit::error());
                }
            },
            260 => info.right_click(&mut commands, ButtonState::Pressed),
            261 => info.right_click(&mut commands, ButtonState::Released),
            265 => {
                let furnace = info
                    .ahead()
                    .and_then(|(cell, _)| info.world.open_furnace(cell));
                let Some(id) = furnace else {
                    tracing::error!("tour could not find the furnace");
                    exit.write(AppExit::error());
                    return;
                };
                commands.insert_resource(StockFurnace(id));
            },
            275 => shot(&mut commands, "furnace.png"),
            295 => shot(&mut commands, "furnace-lit.png"),
            297 => {
                // Look away from the lit furnace for the inventory comparisons.
                if let Ok((_, mut look)) = info.player.single_mut() {
                    look.yaw += std::f32::consts::FRAC_PI_2;
                }
            },
            305 => info.timber(Self::FOREST, ["log", "planks", "leaves"]),
            314 => shot(&mut commands, "timber-forest.png"),
            316 => info.timber(Self::COAST, ["log", "planks", "leaves"]),
            325 => shot(&mut commands, "timber-coast.png"),
            // Hover the first plank so its translated name is visible alongside the yield.
            326 => info.point_at(&mut commands, 2 * Inventory::HOTBAR, None),
            331 => shot(&mut commands, "timber-name.png"),
            333 => info.timber(Self::FOREST, ["planks", "fence", "fence_gate"]),
            334 => info.point_at(&mut commands, 0, None),
            342 => shot(&mut commands, "woodwork-forest.png"),
            344 => info.timber(Self::COAST, ["planks", "fence", "fence_gate"]),
            352 => shot(&mut commands, "woodwork-coast.png"),
            360 => keys.press(KeyCode::F4),
            361 => keys.release(KeyCode::F4),
            365 | 415 | 445 | 475 | 520 | 585 => {
                let Ok((player, _)) = info.player.single() else {
                    tracing::error!(
                        "tour lost its player before placing the timber yard"
                    );
                    exit.write(AppExit::error());
                    return;
                };
                // The flat meadow south of spawn keeps the furnace and the player out of frame.
                let base =
                    player.curr.floor().as_ivec3() + IVec3::new(6, 1, 44);
                if *frames == 365 && !info.timber_yard(base) {
                    exit.write(AppExit::error());
                    return;
                }
                if *frames == 475 {
                    // Keep the camera and moon identical on either side of the lamp edit.
                    // Use one pale surface to make the silhouette of the rails readable.
                    let floor = info
                        .world
                        .registry()
                        .block_by_name("birch_planks")
                        .expect("shipped planks");
                    let floor = info.world.registry().default_state(floor);
                    for x in 4..10 {
                        for z in 3..21 {
                            if let Err(error) = info
                                .world
                                .set_block(base + IVec3::new(x, 0, z), floor)
                            {
                                tracing::error!(
                                    "cannot extend the timber deck: {error}"
                                );
                                exit.write(AppExit::error());
                                return;
                            }
                        }
                    }
                    info.daylight.ticks = 9 * voxel_core::DayTime::DAY + 51_500;
                    commands.insert_resource(voxel_scene::WeatherPreset(Some(
                        voxel_core::WeatherKind::Clear,
                    )));
                }
                if *frames == 520 {
                    for (y, name) in [(1, "birch_fence"), (2, "lamp")] {
                        let block = info
                            .world
                            .registry()
                            .block_by_name(name)
                            .expect("shipped lamp and post");
                        let state = info.world.registry().default_state(block);
                        if let Err(error) = info
                            .world
                            .set_block(base + IVec3::new(1, y, 11), state)
                        {
                            tracing::error!(
                                "cannot place {name} in the timber yard: {error}"
                            );
                            exit.write(AppExit::error());
                            return;
                        }
                    }
                }
                // Looking west puts the morning sun behind the camera. Positive
                // Z is on the left, matching the order of the inventory columns.
                let (distance, height, z) = match *frames {
                    365 => (17., 6.4, 12.),
                    415 => (15.5, 6., -11.),
                    445 => (34., 11., 1.),
                    _ => (10., 4., 11.5),
                };
                let eye = base.as_vec3() + Vec3::new(distance, height, z);
                let target = base.as_vec3() + Vec3::new(1.6, 1.7, z);
                let (eye, target) = if *frames == 585 {
                    let source = (base + IVec3::new(1, 2, 11)).as_vec3() + 0.5;
                    let casting = info.lights.iter().any(|(light, pose)| {
                        light.shadow_maps_enabled
                            && pose.translation().distance_squared(source)
                                < 0.001
                    });
                    if !casting {
                        tracing::error!(
                            "no active shadow caster at the yard lamp at {source}"
                        );
                        exit.write(AppExit::error());
                        return;
                    }
                    tracing::info!(
                        "confirmed local shadow caster at the yard lamp at {source}"
                    );
                    (
                        base.as_vec3() + Vec3::new(9.4, 5.9, 16.8),
                        base.as_vec3() + Vec3::new(3.6, 1.24, 11.5),
                    )
                } else {
                    (eye, target)
                };
                for mut camera in &mut spectator {
                    *camera = Transform::from_translation(eye)
                        .looking_at(target, Vec3::Y);
                }
            },
            410 => shot(&mut commands, "yard-forest.png"),
            440 => shot(&mut commands, "yard-coast.png"),
            470 => shot(&mut commands, "yard-all.png"),
            515 => shot(&mut commands, "yard-moonlight.png"),
            580 => shot(&mut commands, "yard-lamp.png"),
            620 => shot(&mut commands, "yard-shadows.png"),
            640 => {
                let fps = info
                    .diagnostics
                    .get(&FrameTimeDiagnosticsPlugin::FPS)
                    .and_then(bevy::diagnostic::Diagnostic::smoothed);
                tracing::info!("tour finished, smoothed fps {:?}", fps);
                exit.write(AppExit::Success);
            },
            _ => {},
        }
    }
}
