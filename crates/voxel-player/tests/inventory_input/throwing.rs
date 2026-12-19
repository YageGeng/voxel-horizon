//! Throws through the native keyboard stream, from both the world and the open inventory.
use super::{button, center, click_slot, common, key, layout, pointer};
use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState::{Pressed, Released};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_player::{CameraMode, InventorySlot, Item, ItemStack, Look, Player};
use voxel_world::{DroppedItem, VoxelWorld};

/// Where the scene's player stands.
const SPOT: Vec3 = Vec3::new(4.5, common::FEET, 6.5);

/// Two distinct hotbar stacks make a throw from the wrong cell observable.
fn scene() -> App {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions {
            grab_mode: CursorGrabMode::Locked,
            ..default()
        },
    ));
    common::place_player(&mut app, SPOT);
    let mut bag = common::inventory_mut(&mut app);
    bag.slots.insert(ItemStack::new(Item::new(1, 64), 1));
    bag.slots.insert(ItemStack::new(Item::new(2, 64), 8));
    app
}

/// Enters the world again: the player left with the old one, so this waits for the new
/// player and puts them back on the scene's spot.
fn reenter(app: &mut App) {
    app.world_mut()
        .resource_mut::<NextState<voxel_core::GameState>>()
        .set(voxel_core::GameState::InGame);
    let spawned = (0..10).any(|_| {
        app.update();
        let world = app.world_mut();
        world.query::<&Player>().iter(world).next().is_some()
    });
    assert!(spawned, "no player in the entered world");
    common::place_player(app, SPOT);
}

/// Reads every live world stack without advancing the simulation.
fn drops(app: &mut App) -> Vec<DroppedItem> {
    let world = app.world_mut();
    world.query::<&DroppedItem>().iter(world).copied().collect()
}

/// Opens the modal with slot two moved to storage and a presented grid.
fn open_storage(app: &mut App) {
    common::swap_slots(&mut common::inventory_mut(app), 1, 10);
    key(app, KeyCode::KeyE, Pressed);
    app.update();
    key(app, KeyCode::KeyE, Released);
    app.update();
    layout(app);
}

/// Selection precedes throwing, holding Q cannot repeat, and either Ctrl applies at press time.
#[test]
fn throws_one_then_the_selected_stack() {
    for ctrl in [KeyCode::ControlLeft, KeyCode::ControlRight] {
        let mut app = scene();
        let world = app.world_mut();
        *world
            .query_filtered::<&mut Look, With<Player>>()
            .single_mut(world)
            .unwrap() = Look {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: std::f32::consts::FRAC_PI_4,
        };
        key(&mut app, KeyCode::Digit2, Pressed);
        key(&mut app, KeyCode::KeyQ, Pressed);
        // A later modifier in the same frame cannot turn a single throw into an entire stack.
        key(&mut app, ctrl, Pressed);
        app.update();
        assert_eq!(common::inventory(&app).stack(1).unwrap().count, 7);
        let first = drops(&mut app);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].stack(), ItemStack::new(Item::new(2, 64), 1));
        let origin = first[0].position();
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            voxel_core::DayTime::TICK,
        ));
        app.update();
        let next = drops(&mut app);
        assert_eq!(next.len(), 1);
        let travel = next[0].position() - origin;
        assert!(travel.x < 0. && travel.y > 0. && travel.z.abs() < 0.001);
        assert!(!next[0].ready());
        key(&mut app, KeyCode::KeyQ, Released);
        key(&mut app, KeyCode::KeyQ, Pressed);
        key(&mut app, ctrl, Released);
        app.update();
        let bag = common::inventory(&app);
        assert!(bag.stack(1).is_none());
        assert_eq!(bag.stack(0).unwrap().count, 1);
        let mut counts: Vec<_> =
            drops(&mut app).iter().map(|d| d.stack().count).collect();
        counts.sort_unstable();
        assert_eq!(counts, [1, 7]);
    }
}

/// Only the hovered storage cell at the key event may be charged, including at high DPI.
#[test]
fn inventory_throws_at_the_key_event_position() {
    let mut app = scene();
    let window = super::primary(&mut app);
    app.world_mut()
        .get_mut::<Window>(window)
        .unwrap()
        .resolution
        .set_scale_factor_override(Some(2.));
    open_storage(&mut app);
    pointer(&mut app, center(10) / 2.);
    key(&mut app, KeyCode::KeyQ, Pressed);
    pointer(&mut app, center(0) / 2.);
    app.update();
    assert_eq!(common::inventory(&app).stack(10).unwrap().count, 7);
    key(&mut app, KeyCode::KeyQ, Released);
    pointer(&mut app, center(10) / 2.);
    key(&mut app, KeyCode::ControlRight, Pressed);
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(0).unwrap().count, 1);
    assert!(bag.stack(10).is_none());
    assert_eq!(
        drops(&mut app)
            .iter()
            .map(|d| u16::from(d.stack().count))
            .sum::<u16>(),
        8
    );
}

/// Like vanilla, releasing a click beyond the panel throws one carried item with the right
/// button and the rest with the left; the press alone throws nothing.
#[test]
fn clicks_beyond_the_panel_throw_the_carried_stack() {
    let mut app = scene();
    open_storage(&mut app);
    click_slot(&mut app, 10, MouseButton::Left);
    pointer(&mut app, Vec2::splat(500.));
    for (mouse, carried) in
        [(MouseButton::Right, Some(7)), (MouseButton::Left, None)]
    {
        let held = common::inventory(&app).carried;
        button(&mut app, mouse, Pressed);
        app.update();
        assert_eq!(common::inventory(&app).carried, held);
        button(&mut app, mouse, Released);
        app.update();
        let bag = common::inventory(&app);
        assert_eq!(bag.carried.map(|stack| stack.count), carried);
    }
    let mut thrown: Vec<_> =
        drops(&mut app).iter().map(|d| d.stack().count).collect();
    thrown.sort_unstable();
    assert_eq!(thrown, [1, 7]);
}

/// Like vanilla, a click on the panel between its slots does nothing, even while carrying.
#[test]
fn clicks_between_slots_keep_the_carried_stack() {
    let mut app = scene();
    open_storage(&mut app);
    click_slot(&mut app, 10, MouseButton::Left);
    // Every node but the slots, the menu panel among them, spans the synthetic grid.
    let world = app.world_mut();
    for (mut node, mut transform) in world
        .query_filtered::<(&mut ComputedNode, &mut UiGlobalTransform), Without<InventorySlot>>()
        .iter_mut(world)
    {
        node.size = Vec2::new(360., 160.);
        *transform = UiGlobalTransform::from_translation(Vec2::new(180., 80.));
    }
    // The gap between the first two storage cells.
    pointer(&mut app, Vec2::new(40., 20.));
    for mouse in [MouseButton::Left, MouseButton::Right] {
        button(&mut app, mouse, Pressed);
        app.update();
        button(&mut app, mouse, Released);
        app.update();
    }
    let bag = common::inventory(&app);
    assert_eq!(bag.carried, Some(ItemStack::new(Item::new(2, 64), 8)));
    assert!(drops(&mut app).is_empty());
}

/// Q over empty space, an empty cell or anything while a stack is carried throws nothing.
#[test]
fn invalid_panel_throws_leave_inventory_untouched() {
    let mut app = scene();
    open_storage(&mut app);
    let previous = common::inventory_ref(&app).last_changed();
    for pos in [Vec2::splat(500.), center(11)] {
        pointer(&mut app, pos);
        key(&mut app, KeyCode::KeyQ, Pressed);
        app.update();
        key(&mut app, KeyCode::KeyQ, Released);
        app.update();
    }
    assert_eq!(common::inventory_ref(&app).last_changed(), previous);
    click_slot(&mut app, 10, MouseButton::Left);
    for pos in [center(10), center(0)] {
        pointer(&mut app, pos);
        key(&mut app, KeyCode::KeyQ, Pressed);
        app.update();
        key(&mut app, KeyCode::KeyQ, Released);
        app.update();
    }
    let bag = common::inventory(&app);
    assert_eq!(bag.carried, Some(ItemStack::new(Item::new(2, 64), 8)));
    assert_eq!(bag.stack(0), Some(ItemStack::new(Item::new(1, 64), 1)));
    assert!(drops(&mut app).is_empty());
}

/// Closing the menu with a full bag throws the carried stack that no longer fits.
#[test]
fn closing_with_a_full_bag_throws_the_carried_stack() {
    let mut app = scene();
    open_storage(&mut app);
    click_slot(&mut app, 10, MouseButton::Left);
    let mut bag = common::inventory_mut(&mut app);
    while bag.collect_one(Item::new(3, 64)) {}
    key(&mut app, KeyCode::KeyE, Pressed);
    app.update();
    assert_eq!(common::inventory(&app).carried, None);
    let thrown: Vec<_> = drops(&mut app).iter().map(|d| d.stack()).collect();
    assert_eq!(thrown, [ItemStack::new(Item::new(2, 64), 8)]);
}

/// A flush wall catches the tossed stack until pickup unlocks, even when the bag began full.
#[test]
fn wall_throw_round_trips_a_full_inventory() {
    let mut app = scene();
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            for height in common::GROUND..common::GROUND + 3 {
                world.set_block(IVec3::new(4, height, 5), stone).unwrap();
            }
        })
        .unwrap();
    common::place_player(&mut app, Vec3::new(4.5, common::FEET, 6.301));
    let mut bag = common::inventory_mut(&mut app);
    while bag.collect_one(Item::new(2, 64)) {}
    assert_eq!(bag.stack(1).unwrap().count, 64);
    key(&mut app, KeyCode::Digit2, Pressed);
    key(&mut app, KeyCode::ControlLeft, Pressed);
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    for _ in 0..90 {
        let items = drops(&mut app);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].stack(), ItemStack::new(Item::new(2, 64), 64));
        assert!(items[0].position().z >= 6.149);
        assert!(common::inventory(&app).stack(1).is_none());
        app.update();
    }
    assert!(
        drops(&mut app)[0].position().y < common::FEET + 0.16,
        "item should rest on the floor"
    );
    for _ in 0..50 {
        app.update();
    }
    assert!(drops(&mut app).is_empty());
    assert_eq!(
        common::inventory(&app).stack(1),
        Some(ItemStack::new(Item::new(2, 64), 64))
    );
}

/// An unavailable launch volume, spectator camera or released cursor must preserve the stack.
#[test]
fn unavailable_world_throws_do_not_charge_the_slot() {
    let mut app = scene();
    let previous = common::inventory_ref(&app).last_changed();
    for state in ["spectator", "free_cursor", "obstructed", "unloaded"] {
        let window = super::primary(&mut app);
        *app.world_mut().resource_mut::<CameraMode>() = if state == "spectator"
        {
            CameraMode::Spectator
        } else {
            CameraMode::Player
        };
        app.world_mut()
            .get_mut::<CursorOptions>(window)
            .unwrap()
            .grab_mode = if state == "free_cursor" {
            CursorGrabMode::None
        } else {
            CursorGrabMode::Locked
        };
        if state == "obstructed" {
            let stone = common::id(&app, "stone");
            app.world_mut()
                .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                    world.set_block(IVec3::new(4, common::GROUND + 1, 6), stone)
                })
                .unwrap()
                .unwrap();
        }
        if state == "unloaded" {
            common::place_player(&mut app, Vec3::splat(100.5));
        }
        key(&mut app, KeyCode::KeyQ, Pressed);
        app.update();
        key(&mut app, KeyCode::KeyQ, Released);
        app.update();
        assert!(drops(&mut app).is_empty(), "{state}");
        assert_eq!(
            common::inventory_ref(&app).last_changed(),
            previous,
            "{state}"
        );
    }
}

/// Releasing Ctrl between sessions cannot turn the next world's first Q press into a stack throw.
#[test]
fn throw_modifiers_do_not_survive_the_world() {
    use voxel_core::GameState;

    let mut app = scene();
    key(&mut app, KeyCode::ControlLeft, Pressed);
    app.update();
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Loading);
    app.update();
    key(&mut app, KeyCode::ControlLeft, Released);
    for _ in 0..3 {
        app.update();
    }
    reenter(&mut app);
    common::inventory_mut(&mut app)
        .slots
        .insert(ItemStack::new(Item::new(2, 64), 3));
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    assert_eq!(
        common::inventory(&app).stack(0),
        Some(ItemStack::new(Item::new(2, 64), 2))
    );
}

/// Digits and wheel steps change only the throws that follow them in the native event stream.
#[test]
fn throws_follow_hotbar_selection_order() {
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    use bevy::window::WindowEvent;

    for wheel in [false, true] {
        for select_first in [false, true] {
            let mut app = scene();
            let window = super::primary(&mut app);
            key(&mut app, KeyCode::ControlLeft, Pressed);
            let select = |app: &mut App| {
                if wheel {
                    let event = MouseWheel {
                        unit: MouseScrollUnit::Line,
                        x: 0.,
                        y: -1.,
                        phase: bevy::input::touch::TouchPhase::Moved,
                        window,
                    };
                    app.world_mut().write_message(event);
                    app.world_mut().write_message(WindowEvent::from(event));
                } else {
                    key(app, KeyCode::Digit2, Pressed);
                }
            };
            if select_first {
                select(&mut app);
            }
            key(&mut app, KeyCode::KeyQ, Pressed);
            if !select_first {
                select(&mut app);
            }
            app.update();
            let stacks = drops(&mut app);
            let (slot, item) = if select_first {
                (1, ItemStack::new(Item::new(2, 64), 8))
            } else {
                (0, ItemStack::new(Item::new(1, 64), 1))
            };
            assert_eq!(stacks.len(), 1);
            assert_eq!(
                stacks[0].stack(),
                item,
                "wheel={wheel}, select_first={select_first}"
            );
            assert!(common::inventory(&app).stack(slot).is_none());
            assert_eq!(
                common::local_component::<voxel_player::HotbarSelection>(&app)
                    .index(),
                1
            );
        }
    }
}

/// Capturing the cursor enables only later Q presses; Escape opens the settings, which take
/// the whole frame's input like the inventory key does.
#[test]
fn throws_follow_cursor_capture_order() {
    for capture in [true, false] {
        for change_first in [false, true] {
            let mut app = scene();
            let window = super::primary(&mut app);
            if capture {
                app.world_mut()
                    .get_mut::<CursorOptions>(window)
                    .unwrap()
                    .grab_mode = CursorGrabMode::None;
            }
            let change = |app: &mut App| {
                if capture {
                    button(app, MouseButton::Left, Pressed);
                } else {
                    key(app, KeyCode::Escape, Pressed);
                }
            };
            if change_first {
                change(&mut app);
            }
            key(&mut app, KeyCode::KeyQ, Pressed);
            if !change_first {
                change(&mut app);
            }
            app.update();
            let expected = capture && change_first;
            assert_eq!(
                drops(&mut app).len(),
                usize::from(expected),
                "capture={capture}, change_first={change_first}"
            );
            assert_eq!(common::inventory(&app).stack(0).is_none(), expected);
            assert_eq!(
                app.world().get::<CursorOptions>(window).unwrap().grab_mode
                    != CursorGrabMode::None,
                capture
            );
        }
    }
}

/// A physical modifier held through loading is already down at the next world's first throw.
#[test]
fn ctrl_held_during_loading_applies_to_the_first_throw() {
    use voxel_core::GameState;
    for ctrl in [KeyCode::ControlLeft, KeyCode::ControlRight] {
        let mut app = scene();
        app.world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::Loading);
        app.update();
        key(&mut app, ctrl, Pressed);
        for _ in 0..4 {
            app.update();
        }
        reenter(&mut app);
        common::inventory_mut(&mut app)
            .slots
            .insert(ItemStack::new(Item::new(2, 64), 8));
        key(&mut app, KeyCode::KeyQ, Pressed);
        app.update();
        let stacks = drops(&mut app);
        assert_eq!(stacks.len(), 1);
        assert_eq!(stacks[0].stack().count, 8, "{ctrl:?}");
        assert!(common::inventory(&app).stack(0).is_none());
    }
}

/// A click that acquires mouse capture cannot mine, even when Q throws later in the same frame.
#[test]
fn capturing_click_does_not_mine_the_target() {
    use voxel_player::Target;
    use voxel_world::{ReadVoxels, VoxelReader};
    let mut app = scene();
    let cell = IVec3::new(4, common::GROUND + 1, 4);
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, stone)
        })
        .unwrap()
        .unwrap();
    app.update();
    app.update();
    assert_eq!(app.world().resource::<Target>().0.unwrap().cell, cell);
    let window = super::primary(&mut app);
    app.world_mut()
        .get_mut::<CursorOptions>(window)
        .unwrap()
        .grab_mode = CursorGrabMode::None;
    button(&mut app, MouseButton::Left, Pressed);
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    assert_eq!(app.world_mut().run_system_once(move |world: VoxelReader<'_, '_>| world.block(cell)).unwrap(), Some(stone));
    let items = drops(&mut app);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].stack(), ItemStack::new(Item::new(1, 64), 1));
}

/// A captured number key and Ctrl-Q preserve order on the remote intent stream without charging the mirror.
#[test]
fn remote_throw_forwards_ordered_hotbar_intents() {
    use voxel_player::RemoteBlockAction;
    let mut app = scene();
    app.insert_resource(voxel_world::RemoteWorld);
    key(&mut app, KeyCode::Digit2, Pressed);
    key(&mut app, KeyCode::ControlLeft, Pressed);
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    let events: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<RemoteBlockAction>>()
        .drain()
        .collect();
    assert!(matches!(
        events.as_slice(),
        [
            RemoteBlockAction::SelectHotbar { slot: 1 },
            RemoteBlockAction::DropHeld { all: true }
        ]
    ));
    assert_eq!(
        common::inventory(&app)
            .stack(1)
            .expect("original stack")
            .count,
        8
    );
    assert!(drops(&mut app).is_empty());
}
