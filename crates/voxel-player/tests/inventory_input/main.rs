//! Exercises survival hotbar selection and inventory focus through Bevy input.
mod avatar_screen;
mod chest;
#[path = "../common/mod.rs"]
mod common;
mod crafting;
mod furnace;
mod hafting;
mod menu;
mod offhand;
mod roulette;
mod settings;
mod shader_settings;
mod throwing;

use common::{key, named, tap};

use std::time::Duration;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::{
    ButtonState,
    mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel},
};
use bevy::picking::backend::HitData;
use bevy::picking::events::{Pointer, PointerClick, PointerPress};
use bevy::picking::pointer::{Location, PointerButton, PointerId};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{
    CursorGrabMode, CursorMoved, CursorOptions, PrimaryWindow, WindowEvent,
    WindowRef,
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
    app.world().resource::<HotbarSelection>().index()
}

/// Empty cells are selectable. Fractional, multi-notch, horizontal and vertical scrolling wrap.
#[test]
fn nine_slots_wrap_even_when_empty() {
    let mut app = common::player_app(true);
    key(&mut app, KeyCode::Digit9, ButtonState::Pressed);
    app.update();
    assert_eq!(app.world().resource::<HotbarSelection>().index(), 8);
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
    app.world().resource::<Inventory>().stack(slot)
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
        app.world_mut()
            .resource_mut::<Inventory>()
            .collect_one(Item::new(log, 64));
    }
    common::place_player(&mut app, Vec3::new(0.5, 0., 0.5));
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
    let bag = app.world().resource::<Inventory>();
    assert!(bag.stack(0).is_none() && bag.carried.is_none());
    assert_eq!(bag.stack(9).unwrap().count, 1);
    assert_eq!(bag.stack(10).unwrap().count, 2);
    click_slot(&mut app, 10, MouseButton::Left);
    assert_eq!(
        app.world().resource::<Inventory>().carried.unwrap().count,
        2
    );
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
    let bag = world.resource::<Inventory>();
    assert_eq!(bag.carried, None);
    assert_eq!(bag.stack(9).unwrap().count, 3, "merged back on close");
    assert!(bag.stack(10).is_none());
    let cell = world
        .run_system_once(|reader: VoxelReader<'_, '_>| {
            reader.block(IVec3::NEG_Y)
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

/// Spawns the focused window with its cursor captured, as in play.
fn capture(app: &mut App) -> Entity {
    app.world_mut()
        .spawn((
            Window::default(),
            PrimaryWindow,
            CursorOptions {
                grab_mode: CursorGrabMode::Locked,
                visible: false,
                ..default()
            },
        ))
        .id()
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

/// Presses and clicks `button` on the entity named `name`, as the picking backend reports a
/// real click over `window`.
fn click_named(
    app: &mut App,
    window: Entity,
    name: &str,
    button: PointerButton,
) {
    let target = named(app, name).expect("clicked entity exists");
    let location = Location {
        target: bevy::camera::NormalizedRenderTarget::Window(
            WindowRef::Entity(window)
                .normalize(Some(window))
                .expect("window target"),
        ),
        position: Vec2::ZERO,
    };
    let pointer = Pointer::new(PointerId::Mouse, location);
    let hit = HitData::new(window, 0.0, None, None);
    app.world_mut().trigger(PointerPress {
        entity: target,
        pointer: pointer.clone(),
        button,
        hit: hit.clone(),
        count: 1,
    });
    app.world_mut().trigger(PointerClick {
        entity: target,
        pointer,
        button,
        hit,
        duration: Duration::from_millis(10),
        count: 1,
    });
    app.update();
}
