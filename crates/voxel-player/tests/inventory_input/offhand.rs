//! The off-hand cell: F swaps it with the selected or hovered slot, and shift-clicks move it.
use super::{
    button, center, click_slot, common, key, layout, named, pointer, stack, tap,
};
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_player::{Inventory, Item, ItemStack};

const STONE: Item = Item::new(1, 64);
const TORCH: Item = Item::new(2, 64);
const PICK: Item = Item::new(3, 1);

/// A player holding `stacks`, playing with a captured cursor.
fn playing(stacks: &[(usize, ItemStack)]) -> App {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions {
            grab_mode: CursorGrabMode::Locked,
            ..default()
        },
    ));
    app.world_mut().resource_mut::<Inventory>().slots =
        stacks.iter().copied().collect();
    app.update();
    app
}

/// [`playing`] with the inventory screen open and laid out.
fn browsing(stacks: &[(usize, ItemStack)]) -> App {
    let mut app = playing(stacks);
    tap(&mut app, KeyCode::KeyE);
    layout(&mut app);
    app
}

/// In play, F swaps the selected hotbar slot with the off hand, and again swaps back.
#[test]
fn f_swaps_selected_and_offhand() {
    let pick = ItemStack::new(PICK, 1);
    let torches = ItemStack::new(TORCH, 4);
    let mut app = playing(&[(0, pick), (Inventory::OFFHAND, torches)]);
    tap(&mut app, KeyCode::KeyF);
    assert_eq!(
        (stack(&app, 0), stack(&app, Inventory::OFFHAND)),
        (Some(torches), Some(pick))
    );
    tap(&mut app, KeyCode::KeyF);
    assert_eq!(
        (stack(&app, 0), stack(&app, Inventory::OFFHAND)),
        (Some(pick), Some(torches))
    );
}

/// Equal stacks trade places without merging.
#[test]
fn f_swaps_same_items_without_merging() {
    let mut app = playing(&[
        (0, ItemStack::new(STONE, 3)),
        (Inventory::OFFHAND, ItemStack::new(STONE, 5)),
    ]);
    tap(&mut app, KeyCode::KeyF);
    assert_eq!(
        (stack(&app, 0), stack(&app, Inventory::OFFHAND)),
        (
            Some(ItemStack::new(STONE, 5)),
            Some(ItemStack::new(STONE, 3))
        )
    );
}

/// In the inventory screen, F swaps the hovered slot with the off hand.
#[test]
fn f_in_menu_swaps_hovered_with_offhand() {
    let stones = ItemStack::new(STONE, 8);
    let mut app = browsing(&[(12, stones)]);
    pointer(&mut app, center(12));
    tap(&mut app, KeyCode::KeyF);
    assert_eq!(
        (stack(&app, 12), stack(&app, Inventory::OFFHAND)),
        (None, Some(stones))
    );
}

/// F does nothing while the pointer carries a stack.
#[test]
fn f_while_carrying_does_nothing() {
    let torches = ItemStack::new(TORCH, 4);
    let mut app = browsing(&[
        (12, ItemStack::new(STONE, 8)),
        (Inventory::OFFHAND, torches),
    ]);
    click_slot(&mut app, 12, MouseButton::Left);
    let before = app.world().resource::<Inventory>().clone();
    assert!(before.carried.is_some());
    pointer(&mut app, center(13));
    tap(&mut app, KeyCode::KeyF);
    assert_eq!(*app.world().resource::<Inventory>(), before);
}

/// Shift-clicking the off hand moves it into storage, and no other slot shift-clicks into
/// the off hand.
#[test]
fn shift_click_offhand_goes_to_storage() {
    let torches = ItemStack::new(TORCH, 4);
    let mut app = browsing(&[
        (Inventory::OFFHAND, torches),
        (0, ItemStack::new(STONE, 8)),
    ]);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click_slot(&mut app, Inventory::OFFHAND, MouseButton::Left);
    assert_eq!(stack(&app, Inventory::OFFHAND), None);
    assert_eq!(stack(&app, Inventory::HOTBAR), Some(torches));
    super::pause(&mut app);
    click_slot(&mut app, 0, MouseButton::Left);
    assert_eq!(stack(&app, Inventory::OFFHAND), None);
    assert_eq!(
        stack(&app, Inventory::HOTBAR + 1),
        Some(ItemStack::new(STONE, 8))
    );
    button(&mut app, MouseButton::Left, ButtonState::Released);
}

/// Q throws from the main hand only: an empty selected slot throws nothing, even with a
/// stack in the off hand.
#[test]
fn q_throws_only_the_main_hand() {
    let torches = ItemStack::new(TORCH, 4);
    let mut app = playing(&[(Inventory::OFFHAND, torches)]);
    tap(&mut app, KeyCode::KeyQ);
    app.update();
    assert_eq!(stack(&app, Inventory::OFFHAND), Some(torches));
    let world = app.world_mut();
    assert_eq!(
        world
            .query::<&voxel_world::DroppedItem>()
            .iter(world)
            .count(),
        0
    );
}

/// Whether the HUD shows its off-hand cell.
fn hud_offhand_shown(app: &mut App) -> bool {
    let cell = named(app, "Off hand slot").expect("the HUD off-hand cell");
    app.world().get::<Visibility>(cell) != Some(&Visibility::Hidden)
}

/// The HUD shows the off-hand cell only while the off hand holds something.
#[test]
fn offhand_hud_follows_the_offhand() {
    let mut app = playing(&[]);
    assert!(!hud_offhand_shown(&mut app));
    app.world_mut().resource_mut::<Inventory>().slots =
        [(Inventory::OFFHAND, ItemStack::new(TORCH, 1))]
            .into_iter()
            .collect();
    app.update();
    assert!(hud_offhand_shown(&mut app));
    app.world_mut()
        .resource_mut::<Inventory>()
        .slots
        .take_one(Inventory::OFFHAND);
    app.update();
    assert!(!hud_offhand_shown(&mut app));
}
