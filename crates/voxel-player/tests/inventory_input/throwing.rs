//! Throws through the native keyboard stream, from both the world and the open inventory.
use super::{button, center, click_slot, common, key, layout, pointer};
use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState::{Pressed, Released};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_player::{
    CameraMode, Inventory, Item, ItemStack, Look, Player, TransferAmount,
};
use voxel_world::{DroppedItem, VoxelWorld};

/// Where the scene's player stands.
const SPOT: Vec3 = Vec3::new(4.5, 0., 6.5);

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
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    bag.slots.insert(ItemStack {
        item: Item::new(1, 64),
        count: 1,
    });
    bag.slots.insert(ItemStack {
        item: Item::new(2, 64),
        count: 8,
    });
    app
}

/// Enters the world again: the player left with the old one, so this waits for the new
/// player and puts them back on the scene's spot.
fn reenter(app: &mut App) {
    app.world_mut()
        .resource_mut::<NextState<voxel_assets::GameState>>()
        .set(voxel_assets::GameState::InGame);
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
    assert!(app.world_mut().resource_mut::<Inventory>().transfer(
        1,
        10,
        TransferAmount::Stack
    ));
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
        assert_eq!(
            app.world().resource::<Inventory>().stack(1).unwrap().count,
            7
        );
        let first = drops(&mut app);
        assert_eq!(first.len(), 1);
        assert_eq!(
            first[0].stack(),
            ItemStack {
                item: Item::new(2, 64),
                count: 1
            }
        );
        let origin = first[0].position();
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
        let bag = app.world().resource::<Inventory>();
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
    assert_eq!(
        app.world().resource::<Inventory>().stack(10).unwrap().count,
        7
    );
    key(&mut app, KeyCode::KeyQ, Released);
    pointer(&mut app, center(10) / 2.);
    key(&mut app, KeyCode::ControlRight, Pressed);
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    let bag = app.world().resource::<Inventory>();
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

/// A completed click selection leaves Q available for the hovered stack.
#[test]
fn inventory_throws_from_hover_with_another_slot_selected() {
    let mut app = scene();
    open_storage(&mut app);
    click_slot(&mut app, 0, MouseButton::Left);
    pointer(&mut app, center(10));
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
    assert_eq!(
        app.world().resource::<Inventory>().stack(10).unwrap().count,
        7
    );
    assert_eq!(
        drops(&mut app)[0].stack(),
        ItemStack {
            item: Item::new(2, 64),
            count: 1
        }
    );
}

/// Empty space, empty cells, dragging and closing the panel cannot throw from the hotbar.
#[test]
fn invalid_panel_throws_leave_inventory_untouched() {
    let mut app = scene();
    open_storage(&mut app);
    let previous = app.world().resource_ref::<Inventory>().last_changed();
    for pos in [Vec2::splat(500.), center(11)] {
        pointer(&mut app, pos);
        key(&mut app, KeyCode::KeyQ, Pressed);
        app.update();
        key(&mut app, KeyCode::KeyQ, Released);
        app.update();
    }
    pointer(&mut app, center(10));
    button(&mut app, MouseButton::Left, Pressed);
    pointer(&mut app, center(0));
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    key(&mut app, KeyCode::KeyQ, Released);
    app.update();
    key(&mut app, KeyCode::KeyQ, Pressed);
    key(&mut app, KeyCode::Escape, Pressed);
    app.update();
    assert_eq!(
        app.world().resource_ref::<Inventory>().last_changed(),
        previous
    );
    assert!(drops(&mut app).is_empty());
}

/// A flush wall catches the tossed stack until pickup unlocks, even when the bag began full.
#[test]
fn wall_throw_round_trips_a_full_inventory() {
    let mut app = scene();
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            for height in 0..3 {
                world.set_block(IVec3::new(4, height, 5), stone).unwrap();
            }
        })
        .unwrap();
    common::place_player(&mut app, Vec3::new(4.5, 0., 6.301));
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    while bag.collect_one(Item::new(2, 64)) {}
    assert_eq!(bag.stack(1).unwrap().count, 64);
    key(&mut app, KeyCode::Digit2, Pressed);
    key(&mut app, KeyCode::ControlLeft, Pressed);
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    for _ in 0..90 {
        let items = drops(&mut app);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].stack(),
            ItemStack {
                item: Item::new(2, 64),
                count: 64
            }
        );
        assert!(items[0].position().z >= 6.149);
        assert!(app.world().resource::<Inventory>().stack(1).is_none());
        app.update();
    }
    assert!(
        drops(&mut app)[0].position().y < 0.16,
        "item should rest on the floor"
    );
    for _ in 0..50 {
        app.update();
    }
    assert!(drops(&mut app).is_empty());
    assert_eq!(
        app.world().resource::<Inventory>().stack(1),
        Some(ItemStack {
            item: Item::new(2, 64),
            count: 64
        })
    );
}

/// An unavailable launch volume, spectator camera or released cursor must preserve the stack.
#[test]
fn unavailable_world_throws_do_not_charge_the_slot() {
    let mut app = scene();
    let previous = app.world().resource_ref::<Inventory>().last_changed();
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
                    world.set_block(IVec3::new(4, 1, 6), stone)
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
            app.world().resource_ref::<Inventory>().last_changed(),
            previous,
            "{state}"
        );
    }
}

/// Releasing Ctrl between sessions cannot turn the next world's first Q press into a stack throw.
#[test]
fn throw_modifiers_do_not_survive_the_world() {
    use voxel_assets::GameState;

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
    app.world_mut()
        .resource_mut::<Inventory>()
        .slots
        .insert(ItemStack {
            item: Item::new(2, 64),
            count: 3,
        });
    key(&mut app, KeyCode::KeyQ, Pressed);
    app.update();
    assert_eq!(
        app.world().resource::<Inventory>().stack(0),
        Some(ItemStack {
            item: Item::new(2, 64),
            count: 2
        })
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
                (
                    1,
                    ItemStack {
                        item: Item::new(2, 64),
                        count: 8,
                    },
                )
            } else {
                (
                    0,
                    ItemStack {
                        item: Item::new(1, 64),
                        count: 1,
                    },
                )
            };
            assert_eq!(stacks.len(), 1);
            assert_eq!(
                stacks[0].stack(),
                item,
                "wheel={wheel}, select_first={select_first}"
            );
            assert!(app.world().resource::<Inventory>().stack(slot).is_none());
            assert_eq!(
                app.world()
                    .resource::<voxel_player::HotbarSelection>()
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
            assert_eq!(
                app.world().resource::<Inventory>().stack(0).is_none(),
                expected
            );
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
    use voxel_assets::GameState;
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
        app.world_mut()
            .resource_mut::<Inventory>()
            .slots
            .insert(ItemStack {
                item: Item::new(2, 64),
                count: 8,
            });
        key(&mut app, KeyCode::KeyQ, Pressed);
        app.update();
        let stacks = drops(&mut app);
        assert_eq!(stacks.len(), 1);
        assert_eq!(stacks[0].stack().count, 8, "{ctrl:?}");
        assert!(app.world().resource::<Inventory>().stack(0).is_none());
    }
}

/// A click that acquires mouse capture cannot mine, even when Q throws later in the same frame.
#[test]
fn capturing_click_does_not_mine_the_target() {
    use voxel_player::Target;
    use voxel_world::{ReadVoxels, VoxelReader};
    let mut app = scene();
    let cell = IVec3::new(4, 1, 4);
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
    assert_eq!(
        items[0].stack(),
        ItemStack {
            item: Item::new(1, 64),
            count: 1
        }
    );
}
