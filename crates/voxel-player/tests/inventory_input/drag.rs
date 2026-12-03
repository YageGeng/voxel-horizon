//! Dropping and cancelling stacks through the native input stream.
use super::{
    button, center, click_slot, common, key, layout, pointer, primary,
};
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::window::{
    CursorLeft, CursorOptions, PrimaryWindow, WindowEvent, WindowFocused,
    WindowResized,
};
use voxel_player::Item;
use voxel_player::{Inventory, TransferAmount};

/// A focused native window with the inventory open, two kinds, and a stack in storage.
fn drag_scene() -> App {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions::default(),
    ));
    let mut inventory = app.world_mut().resource_mut::<Inventory>();
    for _ in 0..8 {
        inventory.collect_one(Item::new(1, 64));
    }
    inventory.transfer(0, 9, TransferAmount::Stack);
    inventory.collect_one(Item::new(2, 64));
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    app.update();
    key(&mut app, KeyCode::KeyE, ButtonState::Released);
    app.update();
    layout(&mut app);
    app
}

/// Moves a whole stack via the ordered native events, even when all three arrive in one frame.
fn drag(app: &mut App, from: usize, to: usize) {
    pointer(app, center(from));
    button(app, MouseButton::Left, ButtonState::Pressed);
    pointer(app, center(to));
    button(app, MouseButton::Left, ButtonState::Released);
    app.update();
}

/// Both directions reference the same cells, and dropping onto a different kind swaps stacks.
#[test]
fn drag_between_storage_and_hotbar_in_one_frame() {
    let mut app = drag_scene();
    drag(&mut app, 9, 8);
    let bag = app.world().resource::<Inventory>();
    assert!(bag.stack(9).is_none());
    assert_eq!(bag.stack(8).unwrap().count, 8);
    drag(&mut app, 8, 0);
    drag(&mut app, 8, 10);
    let bag = app.world().resource::<Inventory>();
    assert_eq!(bag.stack(0).unwrap().count, 8);
    assert_eq!(bag.stack(10).unwrap().item.id(), 2);
    assert!(bag.stack(8).is_none());
}

/// Reads the real preview node spawned with the modal.
fn preview(app: &mut App) -> Visibility {
    let world = app.world_mut();
    *world
        .query::<(&Name, &Visibility)>()
        .iter(world)
        .find(|(name, _)| name.as_str() == "Dragged stack")
        .expect("drag preview")
        .1
}

/// A preview follows deliberate motion without charging the source; click jitter still selects.
#[test]
fn preview_only_appears_after_drag_threshold() {
    let mut app = drag_scene();
    pointer(&mut app, center(9));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(9) + Vec2::X * 2.);
    app.update();
    assert_eq!(preview(&mut app), Visibility::Hidden);
    pointer(&mut app, center(8));
    button(&mut app, MouseButton::Right, ButtonState::Pressed);
    app.update();
    assert_eq!(preview(&mut app), Visibility::Inherited);
    assert_eq!(
        app.world().resource::<Inventory>().stack(9).unwrap().count,
        8
    );
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!(preview(&mut app), Visibility::Hidden);
    assert!(app.world().resource::<Inventory>().stack(9).is_none());
}

/// Overflow stays in the source, including when the target already contains a full stack.
#[test]
fn drag_merges_only_the_available_capacity() {
    let mut app = drag_scene();
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    for _ in 0..60 {
        bag.collect_one(Item::new(1, 64));
    }
    // The storage stack was filled to 64 first; the other four now occupy hotbar slot two.
    assert_eq!(bag.stack(9).unwrap().count, 64);
    drag(&mut app, 1, 9);
    assert_eq!(
        app.world().resource::<Inventory>().stack(1).unwrap().count,
        4
    );
    drag(&mut app, 9, 1);
    let bag = app.world().resource::<Inventory>();
    assert_eq!(bag.stack(1).unwrap().count, 64);
    assert_eq!(bag.stack(9).unwrap().count, 4);
}

/// An interrupted drag cannot commit later, even if a valid destination receives the release.
#[test]
fn interrupted_drags_conserve_items_and_clear_the_hand() {
    for cancel in [
        "outside",
        "origin",
        "window_left",
        "resize",
        "focus",
        "close",
        "stale",
    ] {
        let mut app = drag_scene();
        pointer(&mut app, center(9));
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
        pointer(&mut app, center(8));
        app.update();
        let window = primary(&mut app);
        match cancel {
            "outside" => pointer(&mut app, Vec2::splat(500.)),
            "origin" => pointer(&mut app, center(9)),
            "window_left" => {
                app.world_mut()
                    .write_message(WindowEvent::from(CursorLeft { window }));
                pointer(&mut app, center(8));
            }
            "resize" => {
                app.world_mut().write_message(WindowEvent::from(
                    WindowResized {
                        window,
                        width: 800.,
                        height: 500.,
                    },
                ));
                pointer(&mut app, center(8));
            }
            "focus" => {
                app.world_mut().write_message(WindowEvent::from(
                    WindowFocused {
                        window,
                        focused: false,
                    },
                ));
            }
            "close" => key(&mut app, KeyCode::Escape, ButtonState::Pressed),
            _ => {
                app.world_mut()
                    .resource_mut::<Inventory>()
                    .collect_one(Item::new(1, 64));
            }
        }
        button(&mut app, MouseButton::Left, ButtonState::Released);
        app.update();
        let bag = app.world().resource::<Inventory>();
        assert!(bag.stack(8).is_none(), "{cancel}");
        assert_eq!(
            bag.stack(9).unwrap().count,
            if cancel == "stale" { 9 } else { 8 }
        );
        if cancel != "close" {
            assert_eq!(preview(&mut app), Visibility::Hidden);
            click_slot(&mut app, 8, MouseButton::Left);
            assert!(
                app.world().resource::<Inventory>().stack(8).is_none(),
                "{cancel} left a click selection"
            );
        }
    }
}

/// A new drag starts from the pressed stack even after another stack was click-selected.
#[test]
fn drag_overrides_an_old_selection_without_moving_it() {
    let mut app = drag_scene();
    click_slot(&mut app, 0, MouseButton::Left);
    drag(&mut app, 9, 8);
    // A stray duplicate release cannot repeat the move, nor leave a selected stack.
    pointer(&mut app, center(10));
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    click_slot(&mut app, 10, MouseButton::Left);
    let bag = app.world().resource::<Inventory>();
    assert_eq!(bag.stack(0).unwrap().item.id(), 2);
    assert_eq!(bag.stack(8).unwrap().count, 8);
    assert!(bag.stack(9).is_none() && bag.stack(10).is_none());
}

/// Window logical coordinates are converted once before testing physical UI rectangles.
#[test]
fn drag_hits_the_correct_hotbar_cell_on_a_scaled_window() {
    let mut app = drag_scene();
    let entity = primary(&mut app);
    app.world_mut()
        .get_mut::<Window>(entity)
        .unwrap()
        .resolution
        .set_scale_factor_override(Some(2.));
    // Present the new scale before sending input against its physical grid.
    app.update();
    pointer(&mut app, center(9) / 2.);
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(8) / 2.);
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!(
        app.world().resource::<Inventory>().stack(8).unwrap().count,
        8
    );
}

/// The target is re-read on release, so a newly occupied cell swaps without losing either kind.
#[test]
fn drop_uses_the_current_destination() {
    let mut app = drag_scene();
    pointer(&mut app, center(9));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(8));
    app.update();
    app.world_mut().resource_mut::<Inventory>().transfer(
        0,
        8,
        TransferAmount::Stack,
    );
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    let bag = app.world().resource::<Inventory>();
    assert_eq!(bag.stack(9).unwrap().item.id(), 2);
    assert_eq!(bag.stack(8).unwrap().count, 8);
}

/// Events before a DPI change use the displayed grid; later releases cannot finish the old drag.
#[test]
fn dpi_change_respects_release_order() {
    for release_first in [true, false] {
        let mut app = drag_scene();
        pointer(&mut app, center(9));
        button(&mut app, MouseButton::Left, ButtonState::Pressed);
        pointer(&mut app, center(10));
        app.update();
        let window = primary(&mut app);
        // Winit has already updated Window by the time the ordered batch is read.
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .resolution
            .set_scale_factor(1.5);
        if release_first {
            button(&mut app, MouseButton::Left, ButtonState::Released);
        }
        app.world_mut().write_message(WindowEvent::from(
            bevy::window::WindowScaleFactorChanged {
                window,
                scale_factor: 1.5,
            },
        ));
        if !release_first {
            button(&mut app, MouseButton::Left, ButtonState::Released);
        }
        app.update();
        let bag = app.world().resource::<Inventory>();
        let expected = if release_first { 10 } else { 9 };
        assert_eq!(bag.stack(expected).map(|s| s.count), Some(8));
        assert!(bag.stack(11).is_none(), "adjacent cell used the new DPI");
        assert_eq!(preview(&mut app), Visibility::Hidden);
    }
}

/// Selection, incompatible destinations and stray clicks must not notify inventory readers.
#[test]
fn only_successful_clicks_mark_inventory_changed() {
    let mut app = drag_scene();
    let original = app.world().resource_ref::<Inventory>().last_changed();
    click_slot(&mut app, 9, MouseButton::Right); // No selection.
    click_slot(&mut app, 9, MouseButton::Left); // Select, without moving.
    click_slot(&mut app, 9, MouseButton::Right); // Same cell.
    click_slot(&mut app, 0, MouseButton::Right); // Different kind.
    assert_eq!(
        app.world().resource_ref::<Inventory>().last_changed(),
        original
    );
    click_slot(&mut app, 10, MouseButton::Right);
    let bag = app.world().resource_ref::<Inventory>();
    assert_ne!(bag.last_changed(), original);
    assert_eq!(bag.stack(9).unwrap().count, 7);
    assert_eq!(bag.stack(10).unwrap().count, 1);
}
