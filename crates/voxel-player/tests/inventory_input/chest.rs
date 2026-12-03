//! Exercises the chest screen through ordinary ray targeting and window input.
use super::*;
use bevy::window::{WindowFocused, WindowScaleFactorChanged};
use voxel_inventory::ItemStack;
use voxel_world::{Chests, DroppedItem, VoxelWorld};

const CELL: IVec3 = IVec3::new(2, 1, 1);

/// Opens a real world block with the player's hotbar occupied.
fn scene() -> App {
    scene_holding(|_| Item::new(1, 64), 4)
}

/// Opens the chest by right-clicking it while holding `count` of the item `held` picks.
fn scene_holding(held: fn(&App) -> Item, count: usize) -> App {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions {
            grab_mode: CursorGrabMode::Locked,
            visible: false,
            ..default()
        },
    ));
    common::place_player(&mut app, Vec3::new(2.5, 0., 4.5));
    let chest = common::id(&app, "test_chest");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(CELL, chest)
        })
        .expect("world editing system runs")
        .expect("chest can be placed in the loaded air cell");
    let item = held(&app);
    for _ in 0..count {
        app.world_mut()
            .resource_mut::<Inventory>()
            .collect_one(item);
    }
    app.update();
    app.update();
    button(&mut app, MouseButton::Right, ButtonState::Pressed);
    app.update();
    button(&mut app, MouseButton::Right, ButtonState::Released);
    app.update();
    app
}

/// Locates the rendered panel and gives the two slot-zero cells distinct hit rectangles.
fn panel_layout(app: &mut App) -> usize {
    let world = app.world_mut();
    let mut count = 0;
    for (slot, mut node, mut transform) in world
        .query::<(&InventorySlot, &mut ComputedNode, &mut UiGlobalTransform)>()
        .iter_mut(world)
    {
        if slot.chest_index().is_some() {
            count += 1;
        }
        let point = if slot.chest_index() == Some(0) {
            Vec2::splat(30.)
        } else if slot.panel_index() == Some(0) {
            Vec2::new(30., 150.)
        } else {
            Vec2::splat(600.)
        };
        node.size = Vec2::splat(38.);
        *transform = UiGlobalTransform::from_translation(point);
    }
    count
}

/// A held pickaxe places nothing, so right-clicking a chest still opens it.
#[test]
fn a_held_pickaxe_still_opens_the_chest() {
    let mut app = scene_holding(|app| common::item(app, "stone_pickaxe"), 1);
    assert_eq!(panel_layout(&mut app), 27);
    let pick = common::item(&app, "stone_pickaxe");
    assert_eq!(
        app.world().resource::<Inventory>().stack(0),
        Some(ItemStack {
            item: pick,
            count: 1
        })
    );
}

/// Equal indices in opposite containers stay independent and the closing click never places a block.
#[test]
fn chest_drag_and_distribute_across_matching_slot_numbers() {
    let mut app = scene();
    assert_eq!(panel_layout(&mut app), 27);
    let bag = Vec2::new(30., 150.);
    let chest = Vec2::splat(30.);
    pointer(&mut app, bag);
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, chest);
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!(app.world().resource::<Inventory>().stack(0), None);
    for state in [ButtonState::Pressed, ButtonState::Released] {
        button(&mut app, MouseButton::Left, state);
        app.update();
    }
    pointer(&mut app, bag);
    button(&mut app, MouseButton::Right, ButtonState::Pressed);
    app.update();
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
    key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    app.update();
    assert_eq!(panel_layout(&mut app), 0);
}

/// A release already in the input queue cannot transfer through a cancelled or invalidated session.
#[test]
fn chest_drag_cancellation_preserves_the_live_source() {
    for cause in ["replace", "unload", "distance", "spectator", "dpi", "focus"]
    {
        let mut app = scene();
        assert_eq!(panel_layout(&mut app), 27);
        pointer(&mut app, Vec2::new(30., 150.));
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
        pointer(&mut app, Vec2::splat(30.));
        app.update();
        let window = primary(&mut app);
        match cause {
            "replace" => {
                let id = common::id(&app, "test_chest");
                app.world_mut()
                    .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
                        w.set_block(CELL, voxel_block::BlockId::AIR).unwrap();
                        w.set_block(CELL, id).unwrap();
                    })
                    .unwrap();
            }
            "unload" => {
                app.world_mut()
                    .resource_mut::<voxel_world::ChunkMap>()
                    .0
                    .remove(&voxel_chunk::ChunkPos::default());
            }
            "distance" => {
                common::place_player(&mut app, Vec3::new(2.5, 0., 15.5))
            }
            "spectator" => key(&mut app, KeyCode::F4, ButtonState::Pressed),
            "dpi" => {
                app.world_mut().write_message(WindowEvent::from(
                    WindowScaleFactorChanged {
                        window,
                        scale_factor: 2.,
                    },
                ));
            }
            _ => {
                app.world_mut().write_message(WindowEvent::from(
                    WindowFocused {
                        window,
                        focused: false,
                    },
                ));
            }
        }
        button(&mut app, MouseButton::Left, ButtonState::Released);
        app.update();
        assert_eq!(
            app.world().resource::<Inventory>().stack(0).unwrap().count,
            4,
            "{cause}"
        );
        if !matches!(cause, "dpi" | "focus") {
            assert_eq!(
                panel_layout(&mut app),
                0,
                "{cause} should close the chest"
            );
        }
    }
}

/// Throw shortcuts debit the hovered world container, including a full-stack Ctrl throw.
#[test]
fn chest_throws_debit_only_the_hovered_container() {
    let mut app = scene();
    assert_eq!(panel_layout(&mut app), 27);
    let id = app
        .world_mut()
        .run_system_once(|mut w: VoxelWorld<'_, '_>| w.open_chest(CELL))
        .unwrap()
        .unwrap();
    for _ in 0..3 {
        app.world_mut()
            .resource_mut::<Chests>()
            .get_mut(id)
            .unwrap()
            .collect_one(Item::new(2, 64));
    }
    pointer(&mut app, Vec2::splat(30.));
    key(&mut app, KeyCode::KeyQ, ButtonState::Pressed);
    app.update();
    assert_eq!(
        app.world()
            .resource::<Chests>()
            .get(id)
            .unwrap()
            .stack(0)
            .unwrap()
            .count,
        2
    );
    key(&mut app, KeyCode::KeyQ, ButtonState::Released);
    key(&mut app, KeyCode::ControlLeft, ButtonState::Pressed);
    key(&mut app, KeyCode::KeyQ, ButtonState::Pressed);
    app.update();
    assert!(
        app.world()
            .resource::<Chests>()
            .get(id)
            .unwrap()
            .stack(0)
            .is_none()
    );
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        4
    );
    let w = app.world_mut();
    let total: u16 = w
        .query::<&DroppedItem>()
        .iter(w)
        .filter(|d| d.stack().item.id() == 2)
        .map(|d| u16::from(d.stack().count))
        .sum();
    assert_eq!(total, 3);
}

/// Cross-container gestures preserve both stacks at capacity and exchange unlike items atomically.
#[test]
fn chest_merge_full_stack_and_swap_conserve_items() {
    for (initial, expected_chest, expected_player) in [
        ((1, 62), (1, 64), (1, 2)),
        ((1, 64), (1, 64), (1, 4)),
        ((2, 9), (1, 4), (2, 9)),
    ] {
        let mut app = scene();
        assert_eq!(panel_layout(&mut app), 27);
        let id = app
            .world_mut()
            .run_system_once(|mut w: VoxelWorld<'_, '_>| w.open_chest(CELL))
            .unwrap()
            .unwrap();
        let item = |(block, count)| ItemStack {
            item: Item::new(block, 64),
            count,
        };
        assert_eq!(
            app.world_mut()
                .resource_mut::<Chests>()
                .get_mut(id)
                .unwrap()
                .insert(item(initial)),
            0
        );
        pointer(&mut app, Vec2::new(30., 150.));
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
        pointer(&mut app, Vec2::splat(30.));
        button(&mut app, MouseButton::Left, ButtonState::Released);
        app.update();
        assert_eq!(
            app.world().resource::<Chests>().get(id).unwrap().stack(0),
            Some(item(expected_chest))
        );
        assert_eq!(
            app.world().resource::<Inventory>().stack(0),
            Some(item(expected_player))
        );
    }
}

/// Mining an occupied chest emits exactly one reusable chest and one drop for each stored stack.
#[test]
fn breaking_a_stored_chest_drops_the_container_and_all_contents() {
    let mut app = scene();
    let id = app
        .world_mut()
        .run_system_once(|mut w: VoxelWorld<'_, '_>| w.open_chest(CELL))
        .unwrap()
        .unwrap();
    let stacks = [
        ItemStack {
            item: Item::new(1, 64),
            count: 12,
        },
        ItemStack {
            item: Item::new(2, 64),
            count: 32,
        },
    ];
    for stack in stacks {
        assert_eq!(
            app.world_mut()
                .resource_mut::<Chests>()
                .get_mut(id)
                .unwrap()
                .insert(stack),
            0
        );
    }
    key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    app.update();
    key(&mut app, KeyCode::Escape, ButtonState::Released);
    app.update();
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    app.update();
    for _ in 0..80 {
        app.update();
    }
    // Opening and closing a menu while the button remains held must not resume mining.
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    app.update();
    assert!(
        app.world()
            .resource::<voxel_render::MiningCracks>()
            .0
            .is_none()
    );
    key(&mut app, KeyCode::KeyE, ButtonState::Released);
    app.update();
    key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    app.update();
    for _ in 0..100 {
        app.update();
    }
    assert!(app.world().resource::<Chests>().get(id).is_some());
    button(&mut app, MouseButton::Left, ButtonState::Released);
    key(&mut app, KeyCode::Escape, ButtonState::Released);
    app.update();
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    app.update();
    for _ in 0..95 {
        app.update();
    }
    let chest = app
        .world()
        .resource::<Chests>()
        .get(id)
        .expect("intact until the final frame");
    assert_eq!(chest.stack(0), Some(stacks[0]));
    app.update();
    let chest_kind = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("test_chest")
        .unwrap();
    let world = app.world_mut();
    assert!(world.resource::<Chests>().get(id).is_none());
    let mut ground: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .map(|drop| (drop.stack().item.id(), drop.stack().count))
        .collect();
    ground.sort_unstable();
    let mut expected = [(1, 12), (2, 32), (chest_kind, 1)];
    expected.sort_unstable();
    assert_eq!(ground, expected);
}

/// Closing a stale chest while Ctrl is released must leave the next world throw at one item.
#[test]
fn stale_chest_observes_modifier_releases_while_discarding_actions() {
    let mut app = scene();
    key(&mut app, KeyCode::ControlLeft, ButtonState::Pressed);
    app.update();
    app.world_mut()
        .run_system_once(|mut world: VoxelWorld<'_, '_>| {
            world.set_block(CELL, voxel_block::BlockId::AIR)
        })
        .unwrap()
        .unwrap();
    key(&mut app, KeyCode::ControlLeft, ButtonState::Released);
    app.update();
    assert_eq!(panel_layout(&mut app), 0);
    key(&mut app, KeyCode::KeyQ, ButtonState::Pressed);
    app.update();
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        3
    );
}

/// A physically stationary pointer should target the current window position when reopening a chest.
#[test]
fn reopening_a_chest_targets_the_stationary_window_pointer() {
    let mut app = scene();
    let win = primary(&mut app);
    assert_eq!(panel_layout(&mut app), 27);
    let id = app
        .world_mut()
        .run_system_once(|mut w: VoxelWorld<'_, '_>| w.open_chest(CELL))
        .unwrap()
        .unwrap();
    app.world_mut()
        .resource_mut::<Chests>()
        .get_mut(id)
        .unwrap()
        .collect_one(Item::new(2, 64));
    // Start on the player's four planks, then close the screen and move the cursor during gameplay.
    pointer(&mut app, Vec2::new(30., 150.));
    app.update();
    key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    app.update();
    key(&mut app, KeyCode::Escape, ButtonState::Released);
    app.update();
    let xy = Vec2::splat(30.);
    app.world_mut()
        .get_mut::<Window>(win)
        .unwrap()
        .set_cursor_position(Some(xy));
    pointer(&mut app, xy);
    app.update();
    button(&mut app, MouseButton::Right, ButtonState::Pressed);
    app.update();
    button(&mut app, MouseButton::Right, ButtonState::Released);
    app.update();
    assert_eq!(panel_layout(&mut app), 27);
    assert_eq!(
        app.world().get::<Window>(win).unwrap().cursor_position(),
        Some(xy)
    );
    key(&mut app, KeyCode::KeyQ, ButtonState::Pressed);
    app.update();
    let bag = app.world().resource::<Inventory>().stack(0);
    let chest = app.world().resource::<Chests>().get(id).unwrap().stack(0);
    assert_eq!(
        bag.unwrap().count,
        4,
        "stationary pointer above the chest must not debit the bag"
    );
    assert!(chest.is_none());
}
