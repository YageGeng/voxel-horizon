//! The Escape settings screen, translated interface text and the hovered item's name.
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, ValueChange};
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};

use super::{button, center, common, key, layout, pointer};
use voxel_player::{
    GameSettings, Inventory, Item, MoveIntent, PlayerCamera, SpectatorCamera,
};

/// A focused window holding a captured cursor, as during play.
fn captured_scene() -> (App, Entity) {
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
    app.update();
    (app, window)
}

/// Presses and releases `code` over two frames.
fn tap(app: &mut App, code: KeyCode) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        key(app, code, state);
        app.update();
    }
}

/// The entity called `name`, if one exists.
fn named(app: &mut App, name: &str) -> Option<Entity> {
    let world = app.world_mut();
    world
        .query::<(Entity, &Name)>()
        .iter(world)
        .find(|(_, n)| n.as_str() == name)
        .map(|(entity, _)| entity)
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

/// Press the control or list entry called `name`, then let the frame apply it.
fn press(app: &mut App, name: &str) {
    let entity = named(app, name).expect("the pressed entity exists");
    app.world_mut().trigger(Activate { entity });
    app.update();
}

/// The language list switches every label to Chinese, the switch, tier segments and slider
/// apply at once, and Done closes the screen; idle frames leave the text alone.
#[test]
fn settings_controls_translate_text_and_move_the_lens() {
    let (mut app, _) = captured_scene();
    tap(&mut app, KeyCode::Escape);
    press(&mut app, "Language setting");
    press(&mut app, "Language choice zh_cn");
    assert_eq!(app.world().resource::<GameSettings>().language, "zh_cn");
    assert!(named(&mut app, "Language choice zh_cn").is_none());
    press(&mut app, "Vsync setting");
    press(&mut app, "High quality");
    let settings = app.world().resource::<GameSettings>();
    assert_eq!(
        (settings.vsync, settings.graphics),
        (false, voxel_player::Graphics::High)
    );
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

/// Hovering a stack names it in the chosen language; empty cells and a carried stack hide
/// the name.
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
    pointer(&mut app, center(0));
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    pointer(&mut app, center(1));
    app.update();
    assert_eq!(shown(&mut app), None);
}
