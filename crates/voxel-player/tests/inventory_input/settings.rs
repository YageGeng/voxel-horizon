//! The Escape settings screen, translated interface text and the hovered item's name.
use bevy::input::ButtonState;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui_widgets::ValueChange;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};

use super::{
    button, captured_scene, center, click_named, common, key, layout, named,
    pointer, tap, texts,
};
use common::press;
use voxel_player::{
    Inventory, Item, MoveIntent, PlayerCamera, SpectatorCamera,
};
use voxel_ui::{GameSettings, ShaderPreset};

/// Escape opens settings that block play and free the cursor; Escape again gives both back.
/// With the inventory open, Escape only closes the inventory.
#[test]
fn escape_opens_settings_that_hold_the_pointer_until_closed() {
    let (mut app, window) = captured_scene();
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Settings screen").is_some());
    let cursor = app.world().get::<CursorOptions>(window).unwrap();
    assert_eq!(
        (cursor.visible, cursor.grab_mode),
        (true, CursorGrabMode::None)
    );
    key(&mut app, KeyCode::KeyW, ButtonState::Pressed);
    app.update();
    let world = app.world_mut();
    assert_eq!(
        world.query::<&MoveIntent>().single(world).unwrap().wish,
        Vec2::ZERO
    );
    key(&mut app, KeyCode::KeyW, ButtonState::Released);
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Settings screen").is_none());
    let cursor = app.world().get::<CursorOptions>(window).unwrap();
    assert_eq!(
        (cursor.visible, cursor.grab_mode),
        (false, CursorGrabMode::Locked)
    );
    key(&mut app, KeyCode::KeyW, ButtonState::Pressed);
    app.update();
    let world = app.world_mut();
    assert_ne!(
        world.query::<&MoveIntent>().single(world).unwrap().wish,
        Vec2::ZERO
    );
    key(&mut app, KeyCode::KeyW, ButtonState::Released);
    tap(&mut app, KeyCode::KeyE);
    assert!(named(&mut app, "menu.inventory").is_some());
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "menu.inventory").is_none());
    assert!(named(&mut app, "Settings screen").is_none());
}

/// The language list switches every label to Chinese, the switch and slider apply at once,
/// and Done closes the screen; idle frames leave the text alone.
#[test]
fn settings_controls_translate_text_and_move_the_lens() {
    let (mut app, _) = captured_scene();
    tap(&mut app, KeyCode::Escape);
    press(&mut app, "Language setting");
    press(&mut app, "Language choice zh_cn");
    assert_eq!(app.world().resource::<GameSettings>().language, "zh_cn");
    assert!(named(&mut app, "Language choice zh_cn").is_none());
    press(&mut app, "Vsync setting");
    assert!(!app.world().resource::<GameSettings>().vsync);
    let shown = texts(&mut app);
    for expected in ["设置", "视野", "简体中文", "背包已满"] {
        assert!(
            shown.iter().any(|t| t == expected),
            "{expected} in {shown:?}"
        );
    }
    let title = named(&mut app, "Camera perspective").unwrap();
    let before = app
        .world()
        .entity(title)
        .get_ref::<Text>()
        .unwrap()
        .last_changed();
    app.update();
    let after = app
        .world()
        .entity(title)
        .get_ref::<Text>()
        .unwrap()
        .last_changed();
    assert_eq!(before, after);
    assert_eq!(app.world().get::<Text>(title).unwrap().0, "第一人称");

    let fov = named(&mut app, "Fov setting").unwrap();
    app.world_mut().trigger(ValueChange {
        source: fov,
        value: 70_f32,
        is_final: true,
    });
    app.update();
    let world = app.world_mut();
    let lenses: Vec<f32> = world
        .query_filtered::<&Projection, Or<(With<PlayerCamera>, With<SpectatorCamera>)>>()
        .iter(world)
        .filter_map(|p| match p {
            Projection::Perspective(lens) => Some(lens.fov),
            _ => None,
        })
        .collect();
    assert_eq!(lenses.len(), 2);
    for lens in lenses {
        assert!((lens - 70f32.to_radians()).abs() < 1e-6);
    }
    assert!(texts(&mut app).iter().any(|t| t == "70°"));

    app.world_mut().resource_mut::<GameSettings>().font = "Noto Sans".into();
    app.update();
    let world = app.world_mut();
    let chosen = world.resource::<GameSettings>().font_source();
    assert!(
        world
            .query::<&TextFont>()
            .iter(world)
            .all(|f| f.font == chosen)
    );
    let late = world.spawn(Text::new("late")).id();
    assert_eq!(world.get::<TextFont>(late).unwrap().font, chosen);

    press(&mut app, "Done setting");
    assert!(named(&mut app, "Settings screen").is_none());
}

/// Hovering a stack names it in the chosen language; empty cells, except the off hand, and
/// a carried stack hide the name.
#[test]
fn hovered_stacks_show_their_translated_name() {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions::default(),
    ));
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    let log = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("log")
        .unwrap();
    app.world_mut()
        .resource_mut::<Inventory>()
        .collect_one(Item::new(log, 64));
    tap(&mut app, KeyCode::KeyE);
    layout(&mut app);
    let tooltip = named(&mut app, "Item name").unwrap();
    let shown = |app: &mut App| {
        let world = app.world();
        (*world.get::<Visibility>(tooltip).unwrap() != Visibility::Hidden)
            .then(|| world.get::<Text>(tooltip).unwrap().0.clone())
    };
    pointer(&mut app, center(0));
    app.update();
    assert_eq!(shown(&mut app).as_deref(), Some("原木"));
    pointer(&mut app, center(1));
    app.update();
    assert_eq!(shown(&mut app), None);
    // Changes while hidden must be reflected when the same stack is hovered again.
    app.world_mut().resource_mut::<GameSettings>().language = "en_us".into();
    app.update();
    pointer(&mut app, center(0));
    app.update();
    assert_eq!(shown(&mut app).as_deref(), Some("Log"));
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    // The empty off-hand cell names itself.
    pointer(&mut app, center(Inventory::OFFHAND));
    app.update();
    assert_eq!(shown(&mut app).as_deref(), Some("副手"));
    pointer(&mut app, center(0));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(1));
    app.update();
    assert_eq!(shown(&mut app), None);
}

/// The new panel must label its first hovered slot even when the previous panel named it too.
#[test]
fn reopened_inventory_labels_the_same_offhand() {
    let (mut app, _) = captured_scene();
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    for _ in 0..2 {
        tap(&mut app, KeyCode::KeyE);
        layout(&mut app);
        pointer(&mut app, center(Inventory::OFFHAND));
        app.update();
        let label = named(&mut app, "Item name").unwrap();
        assert_ne!(
            app.world().get::<Visibility>(label),
            Some(&Visibility::Hidden)
        );
        assert_eq!(app.world().get::<Text>(label).unwrap().0, "副手");
        tap(&mut app, KeyCode::Escape);
    }
}

/// The shader preset box steps forward on a left click and back on a right click, names
/// automatic's resolved preset and shows custom edits as custom.
#[test]
fn preset_button_cycles_both_ways() {
    let (mut app, window) = captured_scene();
    tap(&mut app, KeyCode::Escape);
    let preset =
        |app: &App| app.world().resource::<GameSettings>().shaders.preset;
    assert_eq!(preset(&app), ShaderPreset::Auto);
    assert!(texts(&mut app).iter().any(|t| t == "Automatic (High)"));
    click_named(
        &mut app,
        window,
        "ShaderPreset setting",
        PointerButton::Primary,
    );
    assert_eq!(preset(&app), ShaderPreset::Low);
    click_named(
        &mut app,
        window,
        "ShaderPreset setting",
        PointerButton::Secondary,
    );
    click_named(
        &mut app,
        window,
        "ShaderPreset setting",
        PointerButton::Secondary,
    );
    assert_eq!(preset(&app), ShaderPreset::Ultra);
    app.world_mut()
        .resource_mut::<GameSettings>()
        .shaders
        .custom = true;
    app.update();
    assert!(texts(&mut app).iter().any(|t| t == "Custom"));
}
