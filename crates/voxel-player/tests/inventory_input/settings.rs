//! The Escape settings screen, translated interface text and the hovered item's name.
use bevy::input::ButtonState;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui_widgets::ValueChange;
use bevy::window::{CursorGrabMode, CursorOptions};

use super::{
    button, captured_scene, center, click_named, common, key, layout, named,
    pointer, tap, texts,
};
use common::press;
use voxel_player::{Inventory, MoveIntent, PlayerCamera, SpectatorCamera};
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
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    let birch = common::item(&app, "birch_log");
    common::inventory_mut(&mut app).collect_one(birch);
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
    assert_eq!(shown(&mut app).as_deref(), Some("白桦原木"));
    pointer(&mut app, center(1));
    app.update();
    assert_eq!(shown(&mut app), None);
    // Changes while hidden must be reflected when the same stack is hovered again.
    app.world_mut().resource_mut::<GameSettings>().language = "en_us".into();
    app.update();
    pointer(&mut app, center(0));
    app.update();
    assert_eq!(shown(&mut app).as_deref(), Some("Birch Log"));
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

/// The audio page keeps the original pointer owner and edits only the requested fader.
#[test]
fn audio_sliders_and_mute_survive_navigation() {
    use bevy::ui_widgets::SliderValue;
    use voxel_ui::Skin;

    let (mut app, window) = captured_scene();
    app.world_mut().resource_mut::<GameSettings>().audio.master = 0.425;
    tap(&mut app, KeyCode::Escape);
    press(&mut app, "AudioScreen setting");
    assert!(named(&mut app, "Audio settings screen").is_some());
    assert!(named(&mut app, "Settings screen").is_none());
    let master = named(&mut app, "MasterVolume setting").unwrap();
    let mute = named(&mut app, "MuteAll setting").unwrap();
    assert_eq!(app.world().resource::<GameSettings>().max_fps, 0);
    assert_eq!(
        app.world().get::<SliderValue>(master).unwrap().0.to_bits(),
        43f32.to_bits()
    );
    assert!(texts(&mut app).iter().any(|t| t == "43%"));
    press(&mut app, "MuteAll setting");
    assert_eq!(app.world().get::<Skin>(mute), Some(&Skin::Switch(true)));
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    app.update();
    let labels = texts(&mut app);
    for expected in [
        "声音",
        "主音量",
        "环境声",
        "音效",
        "音乐",
        "全部静音",
        "返回",
    ] {
        assert!(labels.iter().any(|t| t == expected), "{labels:?}");
    }
    let slide = |app: &mut App, name: &str, value: f32| {
        let source = named(app, name).unwrap();
        app.world_mut().trigger(ValueChange {
            source,
            value,
            is_final: false,
        });
        app.update();
    };
    slide(&mut app, "AmbientVolume setting", 39.6);
    slide(&mut app, "EffectsVolume setting", -10.);
    slide(&mut app, "MusicVolume setting", 110.);
    let audio = app.world().resource::<GameSettings>().audio;
    assert!(audio.muted);
    assert_eq!(audio.master.to_bits(), 0.425f32.to_bits());
    assert_eq!(audio.ambient.to_bits(), 0.4f32.to_bits());
    assert_eq!(audio.effects.to_bits(), 0f32.to_bits());
    assert_eq!(audio.music.to_bits(), 1f32.to_bits());
    // Sub-percent movements inside the same step do not restart a deferred save.
    let changed = |app: &App| {
        app.world()
            .get_resource_ref::<GameSettings>()
            .unwrap()
            .last_changed()
    };
    let stamp = changed(&app);
    slide(&mut app, "AmbientVolume setting", 40.1);
    assert_eq!(stamp, changed(&app));
    slide(&mut app, "MasterVolume setting", 0.);
    press(&mut app, "MuteAll setting");
    assert!(!app.world().resource::<GameSettings>().audio.muted);
    assert_eq!(
        app.world()
            .resource::<GameSettings>()
            .audio
            .master
            .to_bits(),
        0f32.to_bits()
    );

    press(&mut app, "AudioBack setting");
    assert!(named(&mut app, "Settings screen").is_some());
    press(&mut app, "AudioScreen setting");
    assert!(texts(&mut app).iter().any(|t| t == "40%"));
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Settings screen").is_some());
    assert!(app.world().get::<CursorOptions>(window).unwrap().visible);
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Settings screen").is_none());
    let cursor = app.world().get::<CursorOptions>(window).unwrap();
    assert_eq!(
        (cursor.visible, cursor.grab_mode),
        (false, CursorGrabMode::Locked)
    );
}

/// The same toast relocalizes in place, fades on real time and expires under an open menu.
#[test]
fn pickup_rows_follow_language_mode_and_real_time() {
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;
    use voxel_player::{CameraMode, ItemStack, Pickup};
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    let item = common::item(&app, "oak_wood");
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    let root = named(&mut app, "Pickup receipts").unwrap();
    let pickup = Pickup::from((ItemStack::new(item, 1), 150));
    app.world_mut().write_message(pickup);
    app.update();
    app.world_mut().write_message(pickup);
    app.update();
    let world = app.world_mut();
    let mut labels = world.query::<(Entity, &Name, &Text)>();
    let (entity, _, _) = labels
        .iter(world)
        .find(|(_, name, text)| {
            name.as_str() == "Pickup text" && text.0 == "+300 橡树带皮木"
        })
        .unwrap();
    assert_eq!(
        labels
            .iter(world)
            .filter(|(_, name, _)| name.as_str() == "Pickup text")
            .count(),
        4
    );
    // Dragging an audio slider should not repaint a perfectly steady receipt.
    let painted = world
        .entity(entity)
        .get_ref::<TextColor>()
        .unwrap()
        .last_changed();
    // Keep preference-only frames at one instant so the fade test has a fixed origin.
    world.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    world.resource_mut::<GameSettings>().audio.effects = 0.5;
    app.update();
    let world = app.world_mut();
    assert_eq!(
        world
            .entity(entity)
            .get_ref::<TextColor>()
            .unwrap()
            .last_changed(),
        painted
    );
    world.resource_mut::<GameSettings>().language = "en_us".into();
    world.insert_resource(CameraMode::Spectator);
    app.update();
    assert_eq!(
        app.world().get::<Visibility>(root),
        Some(&Visibility::Hidden)
    );
    assert_eq!(app.world().get::<Text>(entity).unwrap().0, "+300 Oak Wood");
    app.insert_resource(CameraMode::Player);
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(2500),
    ));
    app.update();
    assert_eq!(
        app.world().get::<Visibility>(root),
        Some(&Visibility::Inherited)
    );
    let alpha = app.world().get::<TextColor>(entity).unwrap().0.alpha();
    assert!((alpha - 0.5).abs() < 0.01, "{alpha}");
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(100),
    ));
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(
        app.world().get::<Visibility>(root),
        Some(&Visibility::Hidden)
    );
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(
        app.world().get::<Visibility>(root),
        Some(&Visibility::Hidden)
    );
}
