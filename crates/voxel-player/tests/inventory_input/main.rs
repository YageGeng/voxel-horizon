//! Exercises survival hotbar selection and inventory focus through Bevy input.
mod chest;
#[path = "../common/mod.rs"]
mod common;
mod crafting;
mod furnace;
mod menu;
mod offhand;
mod settings;
mod shader_settings;
mod survival;
mod throwing;

use common::{capture, click_named, key, named, tap};

use std::time::Duration;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::{
    ButtonState,
    mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel},
};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{
    CursorGrabMode, CursorMoved, CursorOptions, PrimaryWindow, WindowEvent,
};
use voxel_player::{
    HotbarSelection, Inventory, InventorySlot, Look, MoveIntent, Player,
};
use voxel_player::{Item, ItemStack};
use voxel_world::{ReadVoxels, VoxelReader};

/// Sends a mouse press or release through Bevy.
fn button(app: &mut App, button: MouseButton, state: ButtonState) {
    let window = primary(app);
    let event = MouseButtonInput {
        button,
        state,
        window,
    };
    app.world_mut().write_message(event);
    app.world_mut().write_message(WindowEvent::from(event));
}

/// Presses and releases the same mouse button on two successive frames.
fn click(app: &mut App, mouse: MouseButton) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        button(app, mouse, state);
        app.update();
    }
}

/// Advances one frame with a physical wheel or touchpad gesture.
fn wheel(app: &mut App, unit: MouseScrollUnit, x: f32, y: f32) -> usize {
    app.world_mut().write_message(MouseWheel {
        unit,
        x,
        y,
        phase: bevy::input::touch::TouchPhase::Moved,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    common::local_component::<HotbarSelection>(app).index()
}

/// Empty cells are selectable. Fractional, multi-notch, horizontal and vertical scrolling wrap.
#[test]
fn nine_slots_wrap_even_when_empty() {
    let mut app = common::player_app(true);
    key(&mut app, KeyCode::Digit9, ButtonState::Pressed);
    app.update();
    assert_eq!(common::local_component::<HotbarSelection>(&app).index(), 8);
    key(&mut app, KeyCode::Digit9, ButtonState::Released);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Line, 1., 0.), 0);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Line, -1., 0.), 8);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Line, 0., -3.), 2);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Pixel, 0., 50.), 2);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Pixel, 0., 50.), 1);
    key(&mut app, KeyCode::Digit5, ButtonState::Pressed);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Line, 0., -6.), 4);
}

/// A wheel and a touchpad reporting in the same frame each keep their own units and axis.
#[test]
fn mixed_wheel_units_select_the_expected_slot() {
    let mut app = common::player_app(true);
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 2.,
        y: 0.,
        phase: bevy::input::touch::TouchPhase::Moved,
        window: Entity::PLACEHOLDER,
    });
    assert_eq!(wheel(&mut app, MouseScrollUnit::Pixel, 0., -100.), 3);
}

/// E belongs to the player view and restores an already-visible cursor when closing.
#[test]
fn inventory_respects_camera_and_uncaptured_cursor() {
    let mut app = common::player_app(true);
    let window = app
        .world_mut()
        .spawn((Window::default(), PrimaryWindow, CursorOptions::default()))
        .id();
    tap(&mut app, KeyCode::F4);
    tap(&mut app, KeyCode::KeyE);
    let world = app.world_mut();
    assert_eq!(
        world
            .query::<&InventorySlot>()
            .iter(world)
            .filter_map(InventorySlot::panel_index)
            .count(),
        0
    );
    tap(&mut app, KeyCode::F4);
    tap(&mut app, KeyCode::KeyE);
    let world = app.world_mut();
    let cells: Vec<_> = world
        .query::<&InventorySlot>()
        .iter(world)
        .filter_map(InventorySlot::panel_index)
        .collect();
    assert_eq!(cells.len(), Inventory::SLOTS);
    assert!(cells.contains(&Inventory::OFFHAND), "the off-hand cell");
    tap(&mut app, KeyCode::KeyE);
    let cursor = app.world().get::<CursorOptions>(window).unwrap();
    assert!(cursor.visible);
    assert_eq!(cursor.grab_mode, CursorGrabMode::None);
}

/// The bag's stack in `slot`.
fn stack(app: &App, slot: usize) -> Option<ItemStack> {
    common::inventory(app).stack(slot)
}

/// Returns the window that would have generated the native input.
fn primary(app: &mut App) -> Entity {
    let world = app.world_mut();
    world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .expect("one window")
}

/// Provides physical rectangles normally produced by Bevy's UI layout in the windowed game.
fn layout(app: &mut App) {
    let world = app.world_mut();
    for (slot, mut node, mut transform) in world
        .query::<(&InventorySlot, &mut ComputedNode, &mut UiGlobalTransform)>()
        .iter_mut(world)
    {
        if let Some(index) = slot.panel_index() {
            node.size = Vec2::splat(38.);
            *transform = UiGlobalTransform::from_translation(center(index));
        }
    }
}

/// Centers used by the synthetic layout, with storage above the hotbar and the off hand
/// below it.
fn center(index: usize) -> Vec2 {
    if index == Inventory::OFFHAND {
        return Vec2::new(20., 180.);
    }
    Vec2::new(
        (index % 9) as f32 * 40. + 20.,
        ((index / 9 + 3) % 4) as f32 * 40. + 20.,
    )
}

/// Sends the ordered position a native window reports before a button event.
fn pointer(app: &mut App, position: Vec2) {
    let window = primary(app);
    app.world_mut()
        .write_message(WindowEvent::from(CursorMoved {
            window,
            position,
            delta: None,
        }));
}

/// Lets more than the vanilla 250 ms double-click window pass in one frame, so the next click on
/// the same slot is a single one.
fn pause(app: &mut App) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(300),
    ));
    app.update();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1.0 / 64.0),
    ));
}

/// Presses and releases `mouse` at `point`, one frame each.
fn click_at(app: &mut App, point: Vec2, mouse: MouseButton) {
    pointer(app, point);
    click(app, mouse);
}

/// Presses and releases `mouse` over a panel cell, one frame each.
fn click_slot(app: &mut App, index: usize, mouse: MouseButton) {
    click_at(app, center(index), mouse);
}

/// The modal consumes clicks on open and close, restores the captured cursor and conserves
/// stacks, returning the carried one to the bag on close.
#[test]
fn inventory_clicks_move_items_without_changing_the_world() {
    let mut app = common::player_app(true);
    let window = app
        .world_mut()
        .spawn((
            Window::default(),
            PrimaryWindow,
            CursorOptions {
                grab_mode: CursorGrabMode::Locked,
                visible: false,
                ..default()
            },
        ))
        .id();
    let log = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("log")
        .unwrap();
    for _ in 0..3 {
        common::inventory_mut(&mut app).collect_one(Item::new(log, 64));
    }
    common::place_player(&mut app, Vec3::new(0.5, common::FEET, 0.5));
    let world = app.world_mut();
    world
        .query_filtered::<&mut Look, With<Player>>()
        .single_mut(world)
        .unwrap()
        .pitch = -1.5;
    app.update();
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    key(&mut app, KeyCode::KeyW, ButtonState::Pressed);
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    app.update();
    let cursor = app.world().get::<CursorOptions>(window).unwrap();
    assert!(cursor.visible);
    assert_eq!(cursor.grab_mode, CursorGrabMode::None);
    let world = app.world_mut();
    assert_eq!(
        world.query::<&MoveIntent>().single(world).unwrap().wish,
        Vec2::ZERO
    );
    assert_eq!(
        world
            .query::<&InventorySlot>()
            .iter(world)
            .filter_map(InventorySlot::panel_index)
            .count(),
        Inventory::SLOTS
    );
    key(&mut app, KeyCode::KeyE, ButtonState::Released);
    key(&mut app, KeyCode::KeyW, ButtonState::Released);
    button(&mut app, MouseButton::Left, ButtonState::Released);
    key(&mut app, KeyCode::Digit9, ButtonState::Pressed);
    assert_eq!(wheel(&mut app, MouseScrollUnit::Line, 1., 0.), 0);
    layout(&mut app);
    // Pick up three logs, put one down on slot 9 and the other two on slot 10.
    click_slot(&mut app, 0, MouseButton::Left);
    click_slot(&mut app, 9, MouseButton::Right);
    click_slot(&mut app, 10, MouseButton::Left);
    let bag = common::inventory(&app);
    assert!(bag.stack(0).is_none() && bag.carried.is_none());
    assert_eq!(bag.stack(9).unwrap().count, 1);
    assert_eq!(bag.stack(10).unwrap().count, 2);
    click_slot(&mut app, 10, MouseButton::Left);
    assert_eq!(common::inventory(&app).carried.unwrap().count, 2);
    key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    app.update();
    let cursor = app.world().get::<CursorOptions>(window).unwrap();
    assert_eq!(
        (cursor.visible, cursor.grab_mode),
        (false, CursorGrabMode::Locked)
    );
    let world = app.world_mut();
    assert_eq!(
        world
            .query::<&InventorySlot>()
            .iter(world)
            .filter_map(InventorySlot::panel_index)
            .count(),
        0
    );
    let bag = world.get::<Inventory>(common::local_player(world)).unwrap();
    assert_eq!(bag.carried, None);
    assert_eq!(bag.stack(9).unwrap().count, 3, "merged back on close");
    assert!(bag.stack(10).is_none());
    let cell = world
        .run_system_once(|reader: VoxelReader<'_, '_>| {
            reader.block(IVec3::new(0, common::GROUND - 1, 0))
        })
        .unwrap();
    assert_eq!(cell, Some(common::id(&app, "stone")));
}

/// A focused window holding a captured cursor, as during play.
fn captured_scene() -> (App, Entity) {
    let mut app = common::player_app(true);
    let window = capture(&mut app);
    app.update();
    (app, window)
}

/// Every visible text, for checking what the player reads.
fn texts(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    world
        .query::<&Text>()
        .iter(world)
        .map(|text| text.0.clone())
        .collect()
}

/// A camera turn and slot change in the click frame must target the animal, even against sky.
#[test]
fn wildlife_clicks_consume_the_edge_without_predicting_inventory_or_building() {
    use voxel_core::AnimalKind;
    use voxel_player::{AnimalTarget, RemoteBlockAction};
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(20261128));
    common::load_floor(&mut app);
    common::place_player(&mut app, Vec3::new(4.5, common::FEET, 6.5));
    let item = common::item(&app, "veloren_flora/shortgrass");
    let stack = ItemStack::new(item, 2);
    app.insert_resource(voxel_world::RemoteWorld);
    common::inventory_mut(&mut app).slots = [(1, stack)].into_iter().collect();
    common::look_at(&mut app, Vec3::new(9., common::FEET + 1.6, 6.5));
    app.update();
    let body = app
        .world_mut()
        .spawn((
            AnimalTarget {
                id: 42,
                kind: AnimalKind::Sailbuck,
                full: false,
            },
            Transform::from_xyz(4.5, common::FEET, 4.5),
            Visibility::Inherited,
        ))
        .id();
    let events = |app: &mut App| {
        app.world_mut()
            .resource_mut::<Messages<RemoteBlockAction>>()
            .drain()
            .collect::<Vec<_>>()
    };
    // Aim just below the back so the ray stays shallow: it must hit the body,
    // but once the body is hidden it must run out of reach before the floor.
    let back = AnimalKind::Sailbuck.size().y - 0.15;
    common::look_at(&mut app, Vec3::new(4.5, common::FEET + back, 4.5));
    key(&mut app, KeyCode::Digit2, ButtonState::Pressed);
    click(&mut app, MouseButton::Right);
    let sent = events(&mut app);
    assert!(
        matches!(sent.as_slice(),[RemoteBlockAction::SelectHotbar{slot:1},RemoteBlockAction::FeedAnimal{id:42,slot:1,item:sent}] if *sent==item.id()),
        "{sent:?}"
    );
    assert_eq!(common::inventory(&app).stack(1), Some(stack));
    app.world_mut().get_mut::<AnimalTarget>(body).unwrap().full = true;
    click(&mut app, MouseButton::Right);
    assert!(events(&mut app).is_empty());
    app.world_mut().get_mut::<AnimalTarget>(body).unwrap().full = false;
    *app.world_mut().get_mut::<Visibility>(body).unwrap() = Visibility::Hidden;
    click(&mut app, MouseButton::Right);
    assert!(events(&mut app).is_empty());
    *app.world_mut().get_mut::<Visibility>(body).unwrap() =
        Visibility::Inherited;
    app.world_mut().get_mut::<AnimalTarget>(body).unwrap().kind =
        AnimalKind::Hazelcurl;
    let fox_mid = AnimalKind::Hazelcurl.size().y * 0.5;
    common::look_at(&mut app, Vec3::new(4.5, common::FEET + fox_mid, 4.5));
    click(&mut app, MouseButton::Right);
    assert!(events(&mut app).is_empty());
    // Switch to an ordinary placeable item and aim through the body at the floor.
    let stone = common::item(&app, "stone");
    common::inventory_mut(&mut app).slots =
        [(1, ItemStack::new(stone, 2))].into_iter().collect();
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click(&mut app, MouseButton::Right);
    assert!(matches!(
        events(&mut app).as_slice(),
        [RemoteBlockAction::PlaceBlock { sneaking: true, .. }]
    ));
}

/// Aim stays live while a stationary label reacts to food, locale, cooldown and notice expiry.
#[test]
fn wildlife_reticle_tracks_the_current_food_and_language() {
    use voxel_player::{AnimalTarget, FeedNotice};
    use voxel_ui::GameSettings;
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(20261128));
    common::load_floor(&mut app);
    common::place_player(&mut app, Vec3::new(4.5, common::FEET, 6.5));
    app.world_mut().resource_mut::<GameSettings>().language = "en_us".into();
    let item = common::item(&app, "veloren_flora/shortgrass");
    common::inventory_mut(&mut app).slots =
        [(0, ItemStack::new(item, 2))].into_iter().collect();
    let body = app
        .world_mut()
        .spawn((
            AnimalTarget {
                id: 42,
                kind: voxel_core::AnimalKind::Sailbuck,
                full: false,
            },
            Transform::from_xyz(4.5, common::FEET, 4.5),
            Visibility::Inherited,
        ))
        .id();
    common::look_at(&mut app, Vec3::new(4.5, common::FEET + 1., 4.5));
    let check = |app: &mut App, fragment: &str| {
        app.update();
        let world = app.world_mut();
        assert!(
            world
                .query::<(&Text, &Visibility)>()
                .iter(world)
                .any(|(text, visible)| *visible != Visibility::Hidden
                    && text.contains(fragment)),
            "missing hint {fragment}"
        );
    };
    check(&mut app, "Hold suitable food");
    for _ in 0..6 {
        check(&mut app, "Right-click to feed");
    }
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    check(&mut app, "手持合适食物");
    app.world_mut().get_mut::<AnimalTarget>(body).unwrap().full = true;
    check(&mut app, "刚吃过");
    let now = app.world().resource::<Time<Real>>().elapsed_secs_f64();
    app.insert_resource(FeedNotice {
        id: 42,
        key: "hud.animal.busy",
        until: now + 0.15,
    });
    check(&mut app, "请先结束当前操作");
    check(&mut app, "刚吃过");
    app.world_mut().get_mut::<AnimalTarget>(body).unwrap().full = false;
    common::inventory_mut(&mut app).slots = default();
    check(&mut app, "喜欢 ");
    common::look_at(&mut app, Vec3::new(8., common::FEET + 1., 6.5));
    app.update();
    let world = app.world_mut();
    assert!(
        !world
            .query::<(&Text, &Visibility)>()
            .iter(world)
            .any(|(text, visible)| *visible != Visibility::Hidden
                && text.contains("喜欢 "))
    );
}
