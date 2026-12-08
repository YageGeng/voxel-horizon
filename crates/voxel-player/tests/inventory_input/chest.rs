//! Exercises the chest screen through ordinary ray targeting and window input.
use super::*;
use bevy::window::{WindowFocused, WindowScaleFactorChanged};
use voxel_inventory::{Container, ItemStack};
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
        if slot.block_index().is_some() {
            count += 1;
        }
        let point = if slot.block_index() == Some(0) {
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
        Some(ItemStack::new(pick, 1))
    );
}

/// Where the test layout draws the chest's first slot.
const CHEST_SLOT: Vec2 = Vec2::splat(30.);
/// Where the test layout draws the bag's first slot.
const BAG_SLOT: Vec2 = Vec2::new(30., 150.);

/// Presses and releases `mouse` at `point`, one frame each.
pub(super) fn click_at(app: &mut App, point: Vec2, mouse: MouseButton) {
    pointer(app, point);
    for state in [ButtonState::Pressed, ButtonState::Released] {
        button(app, mouse, state);
        app.update();
    }
}

/// The chest the scene opened.
fn chest_id(app: &mut App) -> voxel_world::BlockEntityId {
    app.world_mut()
        .run_system_once(|mut w: VoxelWorld<'_, '_>| w.open_chest(CELL))
        .expect("chest lookup runs")
        .expect("the scene placed a chest")
}

/// Clicks carry stacks between equal slot numbers of the bag and the chest, a shift-click
/// tops up the hotbar, and Escape returns the carried rest to the bag.
#[test]
fn chest_clicks_move_stacks_across_matching_slot_numbers() {
    let mut app = scene();
    assert_eq!(panel_layout(&mut app), 27);
    let id = chest_id(&mut app);
    let planks = |count| Some(ItemStack::new(Item::new(1, 64), count));
    let chest =
        |app: &App| app.world().resource::<Chests>().get(id).unwrap().stack(0);
    let bag = |app: &App| app.world().resource::<Inventory>().stack(0);
    click_at(&mut app, BAG_SLOT, MouseButton::Left);
    click_at(&mut app, CHEST_SLOT, MouseButton::Left);
    assert_eq!((bag(&app), chest(&app)), (None, planks(4)));
    click_at(&mut app, CHEST_SLOT, MouseButton::Right);
    click_at(&mut app, BAG_SLOT, MouseButton::Right);
    assert_eq!((bag(&app), chest(&app)), (planks(1), planks(2)));
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click_at(&mut app, CHEST_SLOT, MouseButton::Left);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Released);
    assert_eq!((bag(&app), chest(&app)), (planks(3), None));
    key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    app.update();
    assert_eq!(panel_layout(&mut app), 0);
    assert_eq!(bag(&app), planks(4));
    assert_eq!(app.world().resource::<Inventory>().carried, None);
}

/// Like vanilla, a shift-click out of the chest fills the hotbar from its right end first.
#[test]
fn chest_shift_clicks_fill_the_hotbar_from_the_right() {
    let mut app = scene();
    panel_layout(&mut app);
    let id = chest_id(&mut app);
    let sand = ItemStack::new(Item::new(9, 64), 5);
    *app.world_mut()
        .resource_mut::<Chests>()
        .get_mut(id)
        .expect("the scene stored the chest") =
        Container::from_iter([(0, sand)]);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click_at(&mut app, CHEST_SLOT, MouseButton::Left);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Released);
    let bag = app.world().resource::<Inventory>();
    assert_eq!(bag.stack(Inventory::HOTBAR - 1), Some(sand));
    assert_eq!(bag.stack(1), None);
}

/// A session that closes or cancels during a drag keeps every item: the release spreads
/// nothing, and a closed session returns the carried stack to the bag.
#[test]
fn chest_drag_cancellation_keeps_every_item() {
    for cause in ["replace", "unload", "distance", "spectator", "dpi", "focus"]
    {
        let mut app = scene();
        assert_eq!(panel_layout(&mut app), 27);
        click_at(&mut app, BAG_SLOT, MouseButton::Left);
        pointer(&mut app, CHEST_SLOT);
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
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
        let bag = app.world().resource::<Inventory>();
        let planks = Some(ItemStack::new(Item::new(1, 64), 4));
        if matches!(cause, "dpi" | "focus") {
            assert_eq!((bag.stack(0), bag.carried), (None, planks), "{cause}");
        } else {
            assert_eq!((bag.stack(0), bag.carried), (planks, None), "{cause}");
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
    let id = chest_id(&mut app);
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

/// A click tops a chest stack up to capacity, adds nothing to a full one and swaps with an
/// unlike one, conserving items in every case.
#[test]
fn chest_merge_full_stack_and_swap_conserve_items() {
    for (initial, expected_chest, expected_carried) in [
        ((1, 62), (1, 64), Some((1, 2))),
        ((1, 64), (1, 64), Some((1, 4))),
        ((2, 9), (1, 4), Some((2, 9))),
    ] {
        let mut app = scene();
        assert_eq!(panel_layout(&mut app), 27);
        let id = chest_id(&mut app);
        let item = |(block, count)| ItemStack::new(Item::new(block, 64), count);
        assert_eq!(
            app.world_mut()
                .resource_mut::<Chests>()
                .get_mut(id)
                .unwrap()
                .insert(item(initial)),
            0
        );
        click_at(&mut app, BAG_SLOT, MouseButton::Left);
        click_at(&mut app, CHEST_SLOT, MouseButton::Left);
        assert_eq!(
            app.world().resource::<Chests>().get(id).unwrap().stack(0),
            Some(item(expected_chest))
        );
        let bag = app.world().resource::<Inventory>();
        assert_eq!(bag.stack(0), None);
        assert_eq!(bag.carried, expected_carried.map(item));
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
        ItemStack::new(Item::new(1, 64), 12),
        ItemStack::new(Item::new(2, 64), 32),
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

/// The chest screen has no off-hand cell, so F over a bag slot changes nothing.
#[test]
fn f_in_chest_does_nothing() {
    let mut app = scene();
    panel_layout(&mut app);
    let before = app.world().resource::<Inventory>().clone();
    pointer(&mut app, BAG_SLOT);
    tap(&mut app, KeyCode::KeyF);
    assert_eq!(*app.world().resource::<Inventory>(), before);
}
