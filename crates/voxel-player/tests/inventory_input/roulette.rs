//! The animation roulette: opening it, playing extra animations, sub-wheels, pages, the
//! lock, and config panels whose values are kept per model.

use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::ui_widgets::ValueChange;
use serde_json::{Value as Json, json};

use super::avatar_screen::avatar_scene;
use super::{common, key, named, tap};
use common::{press, settle};
use voxel_player::{AvatarLibrary, AvatarRoot, ExtraLock, GameSettings};

/// The bow switch's variable in the built-in model.
const BOW: &str = "v.roaming.red_bow_headdress";

/// [`avatar_scene`], plus `wide`: the built-in model with fourteen roulette slots (twelve
/// animations, a sub-wheel `cat` and a config button `cfg` with a slider and a radio).
fn wide_scene(name: &str) -> App {
    let (mut app, _) = avatar_scene(name);
    let dir = app
        .world()
        .resource::<AvatarLibrary>()
        .dir()
        .expect("a model folder")
        .to_owned();
    let copy = dir.join("copy");
    let wide = dir.join("wide");
    std::fs::rename(&copy, &wide).expect("moves the copy");
    let manifest = wide.join("ysm.json");
    let mut index: Json = serde_json::from_slice(
        &std::fs::read(&manifest).expect("reads the index"),
    )
    .expect("parses the index");
    let mut slots = serde_json::Map::new();
    for n in 1..=7 {
        slots.insert(format!("extra{n}"), json!(format!("A{n}")));
    }
    for name in ["idle", "walk", "run", "jump", "swim"] {
        slots.insert(name.to_owned(), json!(name));
    }
    slots.insert("#cat".to_owned(), json!("分类"));
    slots.insert("extra0".to_owned(), json!("#cfg"));
    let properties = index
        .get_mut("properties")
        .and_then(Json::as_object_mut)
        .expect("the index has properties");
    properties.insert("extra_animation".to_owned(), Json::Object(slots));
    properties.insert("extra_animation_classify".to_owned(), json!([
        {"id": "cat", "extra_animation": {"extra3": "A3", "#return": "back"}}
    ]));
    properties.insert("extra_animation_buttons".to_owned(), json!([{
        "id": "cfg",
        "name": "Config",
        "config_forms": [
            {"type": "range", "title": "Size", "description": "",
             "value": "v.size", "step": 0.1, "min": 0.2, "max": 5},
            {"type": "radio", "title": "Type", "description": "",
             "value": "v.type", "labels": {"A": "v.type=0;", "B": "v.type=1; v.hat=2;"}}
        ]
    }]));
    std::fs::write(&manifest, index.to_string()).expect("writes the index");
    app.world_mut()
        .resource_mut::<AvatarLibrary>()
        .rescan("en_us");
    common::listed(&mut app);
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("wide")
    );
    settle(&mut app);
    app
}

/// The worn avatar.
fn avatar(app: &mut App) -> &AvatarRoot {
    let world = app.world_mut();
    world
        .query::<&AvatarRoot>()
        .single(world)
        .expect("one avatar")
}

/// The texts under the entity called `name`.
fn texts_under(app: &mut App, name: &str) -> Vec<String> {
    let root = named(app, name).expect("the entity exists");
    let world = app.world_mut();
    let mut texts = Vec::new();
    let mut stack = vec![root];
    while let Some(entity) = stack.pop() {
        if let Some(text) = world.get::<Text>(entity) {
            texts.push(text.0.clone());
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter());
        }
    }
    texts
}

/// The number of slots shown on the wheel.
fn slots(app: &mut App) -> usize {
    (0..8)
        .take_while(|n| named(app, &format!("Roulette slot {n}")).is_some())
        .count()
}

/// Z opens the wheel; clicking an animation plays it and closes the wheel.
#[test]
fn z_opens_and_clicking_plays() {
    let (mut app, _) = avatar_scene("roulette-open");
    tap(&mut app, KeyCode::KeyZ);
    assert!(named(&mut app, "Roulette").is_some());
    assert_eq!(slots(&mut app), 8);
    press(&mut app, "Roulette slot 1");
    assert!(named(&mut app, "Roulette").is_none());
    assert_eq!(avatar(&mut app).animator().extra_playing(), Some("extra1"));
    tap(&mut app, KeyCode::KeyZ);
    tap(&mut app, KeyCode::KeyZ);
    assert!(named(&mut app, "Roulette").is_none(), "Z closes it again");
}

/// A sub-wheel slot opens its wheel, whose return slot goes back.
#[test]
fn sub_wheel_and_return() {
    let mut app = wide_scene("roulette-sub");
    tap(&mut app, KeyCode::KeyZ);
    press(&mut app, "Roulette next");
    press(&mut app, "Roulette slot 4");
    assert_eq!(slots(&mut app), 2);
    assert!(texts_under(&mut app, "Roulette slot 0").contains(&"A3".into()));
    press(&mut app, "Roulette slot 1");
    assert_eq!(slots(&mut app), 8);
}

/// A page holds eight slots; the next page starts at the ninth.
#[test]
fn pages_hold_eight() {
    let mut app = wide_scene("roulette-pages");
    tap(&mut app, KeyCode::KeyZ);
    assert_eq!(slots(&mut app), 8);
    assert!(texts_under(&mut app, "Roulette slot 0").contains(&"A1".into()));
    press(&mut app, "Roulette next");
    assert_eq!(slots(&mut app), 6);
    assert!(texts_under(&mut app, "Roulette slot 0").contains(&"walk".into()));
    press(&mut app, "Roulette prev");
    assert!(texts_under(&mut app, "Roulette slot 0").contains(&"A1".into()));
}

/// Alt+L locks the extra animation against moving.
#[test]
fn alt_l_toggles_the_lock() {
    let (mut app, _) = avatar_scene("roulette-lock");
    key(&mut app, KeyCode::AltLeft, ButtonState::Pressed);
    tap(&mut app, KeyCode::KeyL);
    key(&mut app, KeyCode::AltLeft, ButtonState::Released);
    app.update();
    assert!(app.world().resource::<ExtraLock>().0);
    tap(&mut app, KeyCode::KeyZ);
    press(&mut app, "Roulette slot 1");
    key(&mut app, KeyCode::KeyW, ButtonState::Pressed);
    for _ in 0..20 {
        app.update();
    }
    assert_eq!(avatar(&mut app).animator().extra_playing(), Some("extra1"));
    key(&mut app, KeyCode::KeyW, ButtonState::Released);
}

/// The bow switch sets its variable and saves it for the model.
#[test]
fn checkbox_sets_and_saves() {
    let (mut app, _) = avatar_scene("roulette-checkbox");
    tap(&mut app, KeyCode::KeyZ);
    press(&mut app, "Roulette slot 0");
    assert!(named(&mut app, "Config panel").is_some());
    press(&mut app, "Config form 0");
    assert_eq!(avatar(&mut app).animator().variable(BOW), Some(1.));
    let configs = &app.world().resource::<GameSettings>().avatar.configs;
    assert_eq!(configs["default"].get(BOW), Some(&1.));
}

/// A slider writes its value, and a radio option runs its statement and is marked chosen.
#[test]
fn range_and_radio() {
    let mut app = wide_scene("roulette-forms");
    tap(&mut app, KeyCode::KeyZ);
    press(&mut app, "Roulette next");
    press(&mut app, "Roulette slot 5");
    let slider = named(&mut app, "Config form 0").expect("the slider");
    app.world_mut().trigger(ValueChange {
        source: slider,
        value: 5_f32,
        is_final: true,
    });
    app.update();
    assert_eq!(avatar(&mut app).animator().variable("v.size"), Some(5.));
    press(&mut app, "Config option 1 1");
    assert_eq!(avatar(&mut app).animator().variable("v.type"), Some(1.));
    app.update();
    let edge = |app: &mut App, name: &str| {
        let entity = named(app, name).expect("the option");
        *app.world().get::<BorderColor>(entity).expect("an outline")
    };
    assert_ne!(
        edge(&mut app, "Config option 1 0"),
        edge(&mut app, "Config option 1 1"),
        "the chosen option stands out"
    );
    let configs = &app.world().resource::<GameSettings>().avatar.configs;
    assert_eq!(configs["wide"].get("v.type"), Some(&1.));
    // What the option set besides its own variable is kept too.
    assert_eq!(configs["wide"].get("v.hat"), Some(&2.));
}

/// Config values belong to their model: another model starts from its own, and coming back
/// restores the saved ones.
#[test]
fn configs_are_kept_per_model() {
    let (mut app, _) = avatar_scene("roulette-per-model");
    tap(&mut app, KeyCode::KeyZ);
    press(&mut app, "Roulette slot 0");
    press(&mut app, "Config form 0");
    tap(&mut app, KeyCode::Escape);
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("copy")
    );
    settle(&mut app);
    assert_eq!(avatar(&mut app).animator().variable(BOW), Some(0.));
    let configs = &app.world().resource::<GameSettings>().avatar.configs;
    assert!(!configs.contains_key("copy"), "{configs:?}");
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("default")
    );
    settle(&mut app);
    assert_eq!(avatar(&mut app).animator().variable(BOW), Some(1.));
}

/// A model that arrives while the wheel is open closes it, so no slot of the old model's
/// wheel acts on the new one.
#[test]
fn swapping_models_closes_the_wheel() {
    let (mut app, _) = avatar_scene("roulette-swap");
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("copy")
    );
    tap(&mut app, KeyCode::KeyZ);
    settle(&mut app);
    assert!(named(&mut app, "Roulette").is_none());
}
