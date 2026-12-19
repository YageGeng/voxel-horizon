//! The player model screen: opening and closing it, the front view it previews in, choosing
//! models and textures.

use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;

use super::common;
use common::{
    capture, click_named, key, named, place_player, press, settle, tap,
};
use voxel_avatar::{AvatarLibrary, AvatarRoot};
use voxel_player::PlayerView;
use voxel_ui::GameSettings;

/// A player wearing the built-in model, with `copy` and a broken `bad` in the model folder
/// of test `name`, and a captured cursor.
pub(super) fn avatar_scene(name: &str) -> (App, Entity) {
    let mut app = common::avatar_app(&common::avatar_models(name));
    let window = capture(&mut app);
    settle(&mut app);
    // Standing on the floor, so extra animations are not cut short by falling.
    place_player(&mut app, Vec3::new(0.5, common::FEET, 0.5));
    for _ in 0..4 {
        app.update();
    }
    (app, window)
}

/// The player's camera view.
fn view(app: &App) -> PlayerView {
    *app.world().resource::<PlayerView>()
}

/// Y opens the screen and turns the camera to face the player; Escape closes it and puts
/// the view back.
#[test]
fn y_opens_and_escape_closes() {
    let (mut app, _) = avatar_scene("screen-open");
    *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
    app.update();
    tap(&mut app, KeyCode::KeyY);
    assert!(named(&mut app, "Avatar screen").is_some());
    assert_eq!(view(&app), PlayerView::Front);
    for id in ["default", "copy", "bad"] {
        let entry = format!("Avatar entry {id}");
        assert!(named(&mut app, &entry).is_some(), "{entry}");
    }
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Avatar screen").is_none());
    assert_eq!(view(&app), PlayerView::Rear);
}

/// Clicking a model starts loading it and wears it once loaded.
#[test]
fn clicking_an_entry_requests_it() {
    let (mut app, _) = avatar_scene("screen-click");
    tap(&mut app, KeyCode::KeyY);
    press(&mut app, "Avatar entry copy");
    // The press frame may already have finished a fast load.
    let loading = app.world().resource::<AvatarLibrary>().loading();
    let settings = &app.world().resource::<GameSettings>().avatar;
    assert!(
        loading == Some("copy") || settings.model == "copy",
        "{loading:?}"
    );
    settle(&mut app);
    let settings = &app.world().resource::<GameSettings>().avatar;
    assert_eq!(settings.model, "copy");
    assert!(named(&mut app, "Avatar screen").is_some(), "stays open");
}

/// A model whose index cannot be read is not loaded.
#[test]
fn broken_entry_cannot_be_chosen() {
    let (mut app, _) = avatar_scene("screen-broken");
    tap(&mut app, KeyCode::KeyY);
    press(&mut app, "Avatar entry bad");
    assert_eq!(app.world().resource::<AvatarLibrary>().loading(), None);
    let settings = &app.world().resource::<GameSettings>().avatar;
    assert_eq!(settings.model, "default");
}

/// The texture box steps forward on a left click and back on a right click.
#[test]
fn texture_cycles() {
    let (mut app, window) = avatar_scene("screen-texture");
    tap(&mut app, KeyCode::KeyY);
    click_named(&mut app, window, "Avatar texture", PointerButton::Primary);
    let texture = |app: &App| {
        app.world()
            .resource::<GameSettings>()
            .avatar
            .texture
            .clone()
    };
    assert_eq!(texture(&app), "blue");
    click_named(&mut app, window, "Avatar texture", PointerButton::Secondary);
    assert_eq!(texture(&app), "default");
}

/// Cycling the texture refreshes its displayed label while preserving the scrollable rows.
#[test]
fn texture_cycle_preserves_model_rows() {
    let (mut app, window) = avatar_scene("screen-texture-rows");
    app.world_mut().resource_mut::<GameSettings>().language = "en_us".into();
    tap(&mut app, KeyCode::KeyY);
    // Opening starts an asynchronous scan, which legitimately replaces the rows once.
    common::listed(&mut app);
    let rows = |app: &mut App| {
        [
            "Avatar entry default",
            "Avatar entry copy",
            "Avatar entry bad",
        ]
        .map(|name| named(app, name).expect("model row exists"))
    };
    let original_rows = rows(&mut app);

    for (button, expected) in [
        (PointerButton::Primary, "Blue"),
        (PointerButton::Secondary, "Default"),
    ] {
        click_named(&mut app, window, "Avatar texture", button);
        let cycle =
            named(&mut app, "Avatar texture").expect("texture control exists");
        let world = app.world();
        let label = world
            .get::<Children>(cycle)
            .expect("texture control has a label")
            .iter()
            .find_map(|child| world.get::<Text>(child))
            .expect("texture label exists");
        assert_eq!(label.0, expected);
        assert_eq!(rows(&mut app), original_rows);
    }
}

/// The settings screen's player model button opens the model screen.
#[test]
fn settings_button_opens_it() {
    let (mut app, _) = avatar_scene("screen-settings");
    tap(&mut app, KeyCode::Escape);
    press(&mut app, "AvatarScreen setting");
    assert!(named(&mut app, "Settings screen").is_none());
    assert!(named(&mut app, "Avatar screen").is_some());
    assert_eq!(view(&app), PlayerView::Front);
    tap(&mut app, KeyCode::Escape);
    assert_eq!(view(&app), PlayerView::First);
}

/// Closing and at once reopening the screen still puts the original view back.
#[test]
fn reopening_keeps_the_view() {
    use bevy::input::ButtonState;

    let (mut app, _) = avatar_scene("screen-reopen");
    *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
    app.update();
    tap(&mut app, KeyCode::KeyY);
    // Escape and Y in one frame: the menu takes Escape, Y waits for the next frame.
    for state in [ButtonState::Pressed, ButtonState::Released] {
        key(&mut app, KeyCode::Escape, state);
        key(&mut app, KeyCode::KeyY, state);
        app.update();
    }
    tap(&mut app, KeyCode::KeyY);
    assert!(named(&mut app, "Avatar screen").is_some(), "open again");
    tap(&mut app, KeyCode::Escape);
    assert_eq!(view(&app), PlayerView::Rear);
}

/// Changing the texture on the screen reaches the animations' `ysm.texture_name`.
#[test]
fn texture_change_reaches_the_animator() {
    let (mut app, window) = avatar_scene("screen-texture-name");
    tap(&mut app, KeyCode::KeyY);
    click_named(&mut app, window, "Avatar texture", PointerButton::Primary);
    app.update();
    let chosen = app
        .world()
        .resource::<GameSettings>()
        .avatar
        .texture
        .clone();
    assert!(!chosen.is_empty());
    let world = app.world_mut();
    let root = world
        .query::<&AvatarRoot>()
        .single(world)
        .expect("one avatar");
    assert_eq!(root.animator().texture(), chosen);
}
