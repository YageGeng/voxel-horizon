//! Vanilla clicks and drags and Mouse Tweaks' gestures through the native input stream.
use super::{
    button, center, click_slot, common, key, layout, pause, pointer, primary,
};
use bevy::input::{
    ButtonState,
    mouse::{MouseScrollUnit, MouseWheel},
    touch::TouchPhase,
};
use bevy::prelude::*;
use bevy::window::{
    CursorLeft, CursorOptions, PrimaryWindow, WindowEvent, WindowFocused,
    WindowResized, WindowScaleFactorChanged,
};
use voxel_player::{HotbarSelection, Inventory, Item, ItemStack};

const STONE: Item = Item::new(1, 64);
const DIRT: Item = Item::new(2, 64);

/// `count` stone.
fn stone(count: u8) -> ItemStack {
    ItemStack::new(STONE, count)
}

/// `count` dirt.
fn dirt(count: u8) -> ItemStack {
    ItemStack::new(DIRT, count)
}

/// A focused window with the inventory open over a bag holding `stacks`.
fn menu_scene(stacks: &[(usize, ItemStack)]) -> App {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions::default(),
    ));
    app.world_mut().resource_mut::<Inventory>().slots =
        stacks.iter().copied().collect();
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    app.update();
    key(&mut app, KeyCode::KeyE, ButtonState::Released);
    app.update();
    layout(&mut app);
    app
}

/// The bag's stack in `slot`.
fn stack(app: &App, slot: usize) -> Option<ItemStack> {
    app.world().resource::<Inventory>().stack(slot)
}

/// The stack the pointer carries.
fn carried(app: &App) -> Option<ItemStack> {
    app.world().resource::<Inventory>().carried
}

/// The count drawn on the carried stack at the pointer; `None` while nothing is drawn.
fn preview(app: &mut App) -> Option<String> {
    let world = app.world_mut();
    let (visible, children) = world
        .query::<(&Name, &Visibility, &Children)>()
        .iter(world)
        .find(|(name, ..)| name.as_str() == "Carried stack")
        .map(|(_, visibility, children)| {
            (*visibility != Visibility::Hidden, children.to_vec())
        })
        .expect("carried stack preview");
    let world = app.world();
    visible.then(|| {
        children
            .iter()
            .find_map(|&child| world.get::<Text>(child))
            .expect("count label")
            .0
            .clone()
    })
}

/// Turns the wheel by `lines` over the pointer, positive upward, through the window.
fn wheel(app: &mut App, lines: f32) {
    let window = primary(app);
    app.world_mut().write_message(WindowEvent::from(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 0.,
        y: lines,
        phase: TouchPhase::Moved,
        window,
    }));
    app.update();
}

/// Left takes a whole stack and puts it all down; right takes the larger half and puts down
/// one; an unlike stack swaps with the carried one, which follows the pointer.
#[test]
fn clicks_pick_up_put_down_and_swap() {
    let mut app = menu_scene(&[(9, stone(8)), (0, dirt(3))]);
    assert_eq!(preview(&mut app), None);
    click_slot(&mut app, 9, MouseButton::Left);
    assert_eq!((stack(&app, 9), carried(&app)), (None, Some(stone(8))));
    assert_eq!(preview(&mut app).as_deref(), Some("8"));
    click_slot(&mut app, 8, MouseButton::Left);
    assert_eq!((stack(&app, 8), carried(&app)), (Some(stone(8)), None));
    assert_eq!(preview(&mut app), None);
    click_slot(&mut app, 8, MouseButton::Right);
    assert_eq!(
        (stack(&app, 8), carried(&app)),
        (Some(stone(4)), Some(stone(4)))
    );
    click_slot(&mut app, 10, MouseButton::Right);
    assert_eq!(
        (stack(&app, 10), carried(&app)),
        (Some(stone(1)), Some(stone(3)))
    );
    click_slot(&mut app, 0, MouseButton::Left);
    assert_eq!(
        (stack(&app, 0), carried(&app)),
        (Some(stone(3)), Some(dirt(3)))
    );
}

/// A left drag while carrying shows the remainder at the pointer and touches nothing until
/// release, when it splits the stack evenly; one painted slot takes everything, like a click.
#[test]
fn left_drag_splits_the_carried_stack_evenly() {
    let mut app = menu_scene(&[(9, stone(8)), (12, stone(63))]);
    click_slot(&mut app, 9, MouseButton::Left);
    pointer(&mut app, center(10));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(11));
    pointer(&mut app, center(12));
    app.update();
    // Eight over three slots is two each, of which the nearly full stack takes one.
    assert_eq!(preview(&mut app).as_deref(), Some("3"));
    assert_eq!(stack(&app, 10), None);
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!(
        [10, 11, 12].map(|slot| stack(&app, slot)),
        [Some(stone(2)), Some(stone(2)), Some(stone(64))]
    );
    assert_eq!(carried(&app), Some(stone(3)));
    pointer(&mut app, center(13));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(13) + Vec2::X);
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!((stack(&app, 13), carried(&app)), (Some(stone(3)), None));
}

/// A quick second click on the emptied slot gathers matching stacks, partial ones first, up
/// to a full stack; after the vanilla 250 ms the second click puts the stack down instead.
#[test]
fn double_click_collects_matching_stacks() {
    let mut app = menu_scene(&[
        (9, stone(8)),
        (10, stone(64)),
        (11, dirt(4)),
        (1, stone(5)),
    ]);
    click_slot(&mut app, 9, MouseButton::Left);
    click_slot(&mut app, 9, MouseButton::Left);
    assert_eq!(carried(&app), Some(stone(64)));
    assert_eq!(
        [1, 10, 11].map(|slot| stack(&app, slot)),
        [None, Some(stone(13)), Some(dirt(4))]
    );
    pause(&mut app);
    click_slot(&mut app, 9, MouseButton::Left);
    assert_eq!((stack(&app, 9), carried(&app)), (Some(stone(64)), None));
}

/// Shift-clicks move stacks from storage to the hotbar, and a quick second one moves the
/// rest of that kind out of storage.
#[test]
fn shift_clicks_move_stacks_between_storage_and_hotbar() {
    let mut app = menu_scene(&[
        (9, stone(8)),
        (10, stone(5)),
        (11, dirt(4)),
        (20, stone(2)),
        (0, dirt(1)),
    ]);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click_slot(&mut app, 9, MouseButton::Left);
    assert_eq!((stack(&app, 9), stack(&app, 1)), (None, Some(stone(8))));
    click_slot(&mut app, 10, MouseButton::Left);
    click_slot(&mut app, 10, MouseButton::Left);
    assert_eq!(
        [1, 10, 20, 11].map(|slot| stack(&app, slot)),
        [Some(stone(15)), None, None, Some(dirt(4))]
    );
    // Back from the hotbar into the first free storage slot.
    pause(&mut app);
    click_slot(&mut app, 1, MouseButton::Left);
    assert_eq!((stack(&app, 1), stack(&app, 9)), (None, Some(stone(15))));
}

/// Mouse Tweaks: Shift with the left button held shift-clicks every slot the pointer enters.
#[test]
fn shift_drag_moves_every_entered_stack() {
    let mut app = menu_scene(&[(9, stone(8)), (10, dirt(4)), (11, stone(2))]);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    pointer(&mut app, center(9));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(10));
    pointer(&mut app, center(11));
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert!((9..12).all(|slot| stack(&app, slot).is_none()));
    assert_eq!(
        (stack(&app, 0), stack(&app, 1)),
        (Some(stone(10)), Some(dirt(4)))
    );
}

/// Mouse Tweaks: a right drag while carrying puts one item into each slot it enters, again on
/// coming back, and none onto an unlike stack.
#[test]
fn right_drag_drips_one_item_per_entered_slot() {
    let mut app = menu_scene(&[(9, stone(8)), (12, dirt(1))]);
    click_slot(&mut app, 9, MouseButton::Left);
    pointer(&mut app, center(10));
    button(&mut app, MouseButton::Right, ButtonState::Pressed);
    for slot in [11, 12, 10] {
        pointer(&mut app, center(slot));
    }
    button(&mut app, MouseButton::Right, ButtonState::Released);
    app.update();
    assert_eq!(
        [10, 11, 12].map(|slot| stack(&app, slot)),
        [Some(stone(2)), Some(stone(1)), Some(dirt(1))]
    );
    assert_eq!(carried(&app), Some(stone(5)));
}

/// Mouse Tweaks: a left drag begun by picking a stack up gathers each matching stack it
/// enters whose items all fit onto the carried one.
#[test]
fn left_drag_after_a_pick_up_gathers_matching_stacks() {
    let mut app = menu_scene(&[
        (9, stone(8)),
        (10, dirt(4)),
        (11, stone(60)),
        (12, stone(50)),
    ]);
    pointer(&mut app, center(9));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    for slot in 10..13 {
        pointer(&mut app, center(slot));
    }
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!(carried(&app), Some(stone(58)));
    assert_eq!(
        [10, 11, 12].map(|slot| stack(&app, slot)),
        [Some(dirt(4)), Some(stone(60)), None]
    );
}

/// Mouse Tweaks: in the inventory, each wheel notch down over a stack sends one item across
/// to the crafting grid and each notch up brings one back; the hotbar selection stays.
#[test]
fn wheel_moves_one_item_per_notch() {
    let mut app = menu_scene(&[(9, stone(8)), (0, dirt(1))]);
    let grid =
        |app: &App| app.world().resource::<Inventory>().crafting.stack(0);
    pointer(&mut app, center(9));
    wheel(&mut app, -2.);
    assert_eq!(
        (stack(&app, 9), grid(&app)),
        (Some(stone(6)), Some(stone(2)))
    );
    wheel(&mut app, 1.);
    assert_eq!(
        (stack(&app, 9), grid(&app)),
        (Some(stone(7)), Some(stone(1)))
    );
    assert_eq!(app.world().resource::<HotbarSelection>().index(), 0);
}

/// Mouse Tweaks: a right press while carrying puts nothing down until the pointer leaves the
/// slot; released there, it is a plain right click, which swaps an unlike stack.
#[test]
fn right_press_without_leaving_is_a_plain_click() {
    let mut app = menu_scene(&[(9, stone(8)), (10, dirt(2))]);
    click_slot(&mut app, 9, MouseButton::Left);
    pointer(&mut app, center(10));
    button(&mut app, MouseButton::Right, ButtonState::Pressed);
    app.update();
    assert_eq!(stack(&app, 10), Some(dirt(2)));
    button(&mut app, MouseButton::Right, ButtonState::Released);
    app.update();
    assert_eq!(
        (stack(&app, 10), carried(&app)),
        (Some(stone(8)), Some(dirt(2)))
    );
}

/// Like vanilla, a shift-click while carrying starts a spread like a plain press, and its release
/// shift-clicks the slot's own stack.
#[test]
fn shift_click_while_carrying_moves_the_slot_on_release() {
    let mut app = menu_scene(&[(9, stone(8)), (10, dirt(2))]);
    click_slot(&mut app, 9, MouseButton::Left);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    pointer(&mut app, center(10));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    app.update();
    assert_eq!(stack(&app, 10), Some(dirt(2)));
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!((stack(&app, 10), stack(&app, 0)), (None, Some(dirt(2))));
    assert_eq!(carried(&app), Some(stone(8)));
}

/// Over a slot, a number key swaps it with that hotbar slot and leaves the selection alone.
#[test]
fn number_keys_swap_the_hovered_slot_with_the_hotbar() {
    let mut app = menu_scene(&[(9, stone(8)), (2, dirt(1))]);
    pointer(&mut app, center(9));
    key(&mut app, KeyCode::Digit3, ButtonState::Pressed);
    app.update();
    assert_eq!(
        (stack(&app, 9), stack(&app, 2)),
        (Some(dirt(1)), Some(stone(8)))
    );
    assert_eq!(app.world().resource::<HotbarSelection>().index(), 0);
}

/// Closing the menu puts the carried stack back into the bag.
#[test]
fn closing_returns_the_carried_stack() {
    let mut app = menu_scene(&[(9, stone(8)), (0, dirt(1))]);
    click_slot(&mut app, 9, MouseButton::Left);
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    app.update();
    assert_eq!(carried(&app), None);
    assert_eq!(stack(&app, 1), Some(stone(8)));
}

/// Leaving the window, a resize, a DPI change or lost focus drops a drag unfinished: its
/// release paints nothing and the stack stays carried.
#[test]
fn interrupted_drags_keep_the_carried_stack() {
    for cancel in ["window_left", "resize", "dpi", "focus"] {
        let mut app = menu_scene(&[(9, stone(8))]);
        click_slot(&mut app, 9, MouseButton::Left);
        pointer(&mut app, center(10));
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
        pointer(&mut app, center(11));
        app.update();
        let window = primary(&mut app);
        let event = match cancel {
            "window_left" => WindowEvent::from(CursorLeft { window }),
            "resize" => WindowEvent::from(WindowResized {
                window,
                width: 800.,
                height: 500.,
            }),
            "dpi" => WindowEvent::from(WindowScaleFactorChanged {
                window,
                scale_factor: 2.,
            }),
            _ => WindowEvent::from(WindowFocused {
                window,
                focused: false,
            }),
        };
        app.world_mut().write_message(event);
        pointer(&mut app, center(11));
        button(&mut app, MouseButton::Left, ButtonState::Released);
        app.update();
        assert!(
            stack(&app, 10).is_none() && stack(&app, 11).is_none(),
            "{cancel}"
        );
        assert_eq!(carried(&app), Some(stone(8)), "{cancel}");
    }
}

/// Window logical coordinates are converted once before testing physical UI rectangles.
#[test]
fn clicks_hit_the_right_cell_on_a_scaled_window() {
    let mut app = menu_scene(&[(9, stone(8))]);
    let entity = primary(&mut app);
    app.world_mut()
        .get_mut::<Window>(entity)
        .unwrap()
        .resolution
        .set_scale_factor_override(Some(2.));
    // Present the new scale before sending input against its physical grid.
    app.update();
    for slot in [9, 8] {
        pointer(&mut app, center(slot) / 2.);
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
        button(&mut app, MouseButton::Left, ButtonState::Released);
    }
    app.update();
    assert_eq!((stack(&app, 8), carried(&app)), (Some(stone(8)), None));
}

/// Clicks, hovering and the wheel over nothing to move leave the bag unchanged for its
/// readers.
#[test]
fn only_effective_clicks_mark_the_inventory_changed() {
    let mut app = menu_scene(&[(9, stone(8))]);
    let original = app.world().resource_ref::<Inventory>().last_changed();
    click_slot(&mut app, 10, MouseButton::Left);
    click_slot(&mut app, 10, MouseButton::Right);
    wheel(&mut app, -1.);
    pointer(&mut app, center(9));
    wheel(&mut app, 1.);
    assert_eq!(
        app.world().resource_ref::<Inventory>().last_changed(),
        original
    );
    click_slot(&mut app, 9, MouseButton::Right);
    assert_ne!(
        app.world().resource_ref::<Inventory>().last_changed(),
        original
    );
}
