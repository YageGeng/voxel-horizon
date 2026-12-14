//! The shader settings screen: categories, cycling choices both ways, change marks against
//! the picked preset, reset, and descriptions of the hovered option.

use bevy::picking::hover::Hovered;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui_widgets::ValueChange;

use super::{captured_scene, click_named, common, named, tap, texts};
use common::press;

use voxel_render::{
    AntiAliasing, ShaderProfile, ShaftQuality, TerrainLighting,
};
use voxel_ui::{GameSettings, ShaderPreset};

/// A captured scene on the high preset with the shader settings screen open.
fn shader_screen() -> (App, Entity) {
    let (mut app, window) = captured_scene();
    app.world_mut()
        .resource_mut::<GameSettings>()
        .shaders
        .preset = ShaderPreset::High;
    tap(&mut app, KeyCode::Escape);
    press(&mut app, "ShaderScreen setting");
    (app, window)
}

/// The anti-aliasing the settings now render with.
fn anti_aliasing(app: &App) -> AntiAliasing {
    app.world()
        .resource::<GameSettings>()
        .shaders
        .effective(ShaderProfile::High)
        .post
        .anti_aliasing
}

/// Rows of the screen that are shown.
fn shown_rows(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query::<(&Name, &Node)>()
        .iter(world)
        .filter(|(name, node)| {
            name.as_str().ends_with(" shader row")
                && node.display != Display::None
        })
        .count()
}

/// The settings screen opens the shader screen; Escape steps back to settings, then to play.
#[test]
fn shader_settings_open_from_settings_and_escape_returns() {
    let (mut app, _) = shader_screen();
    assert!(named(&mut app, "Shader settings screen").is_some());
    assert!(named(&mut app, "Settings screen").is_none());
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Shader settings screen").is_none());
    assert!(named(&mut app, "Settings screen").is_some());
    tap(&mut app, KeyCode::Escape);
    assert!(named(&mut app, "Settings screen").is_none());
}

/// A right click steps a choice back once, a left click forward; returning to the preset's
/// value is no longer custom.
#[test]
fn right_press_then_click_steps_back_once() {
    let (mut app, window) = shader_screen();
    press(&mut app, "Post tab");
    let row = "AntiAliasing shader option";
    click_named(&mut app, window, row, PointerButton::Secondary);
    assert_eq!(anti_aliasing(&app), AntiAliasing::Msaa4);
    assert!(app.world().resource::<GameSettings>().shaders.custom);
    click_named(&mut app, window, row, PointerButton::Primary);
    assert_eq!(anti_aliasing(&app), AntiAliasing::Taa);
    assert!(!app.world().resource::<GameSettings>().shaders.custom);
}

/// Cycle through the terrain reflectance models and reapply the high preset.
#[test]
fn lighting_tab_cycles_and_restores_the_terrain_model() {
    let (mut app, window) = shader_screen();
    let terrain = |app: &App| {
        app.world()
            .resource::<GameSettings>()
            .shaders
            .effective(ShaderProfile::High)
            .lighting
            .terrain
    };
    assert_eq!(terrain(&app), TerrainLighting::BlinnPhong);
    for model in [TerrainLighting::Ashikhmin, TerrainLighting::Lambertian] {
        click_named(
            &mut app,
            window,
            "TerrainLighting shader option",
            PointerButton::Primary,
        );
        assert_eq!(terrain(&app), model);
        assert!(app.world().resource::<GameSettings>().shaders.custom);
    }
    press(&mut app, "Shader reset");
    assert_eq!(terrain(&app), TerrainLighting::BlinnPhong);
    assert!(!app.world().resource::<GameSettings>().shaders.custom);
}

/// An edited value is marked until reset restores the preset.
#[test]
fn edited_rows_are_marked_and_reset_restores_the_base() {
    let (mut app, _) = shader_screen();
    press(&mut app, "Post tab");
    let slider = named(&mut app, "ExposureCompensation shader option").unwrap();
    app.world_mut().trigger(ValueChange {
        source: slider,
        value: 0.5_f32,
        is_final: true,
    });
    app.update();
    let label = named(&mut app, "ExposureCompensation shader value").unwrap();
    let marked = |app: &App| app.world().get::<Text>(label).unwrap().0.clone();
    assert_eq!(marked(&app), "+0.50 EV •");
    let edited = *app.world().get::<TextColor>(label).unwrap();
    press(&mut app, "Shader reset");
    assert!(!app.world().resource::<GameSettings>().shaders.custom);
    assert_eq!(marked(&app), "+0.00 EV");
    assert_ne!(*app.world().get::<TextColor>(label).unwrap(), edited);
    assert!(!texts(&mut app).iter().any(|t| t.ends_with(" •")));
}

/// The eye adaptation switch shows its own option, not vertical sync.
#[test]
fn eye_adaptation_switch_shows_its_own_state() {
    let (mut app, _) = shader_screen();
    app.world_mut().resource_mut::<GameSettings>().vsync = false;
    press(&mut app, "Post tab");
    app.update();
    let switch = named(&mut app, "EyeAdaptation shader option").unwrap();
    let knob = app.world().get::<Children>(switch).unwrap()[0];
    assert_eq!(app.world().get::<Node>(knob).unwrap().left, px(24));
}

/// Hovering a row shows what the option does.
#[test]
fn hovering_a_row_shows_its_description() {
    let (mut app, _) = shader_screen();
    press(&mut app, "Post tab");
    let row = named(&mut app, "Bloom shader row").unwrap();
    app.world_mut().entity_mut(row).insert(Hovered(true));
    app.update();
    let shown = texts(&mut app);
    assert!(
        shown.iter().any(|t| t.starts_with("Light bleeding around")),
        "{shown:?}"
    );
}

/// Each category tab shows only its own rows.
#[test]
fn tabs_switch_the_visible_rows() {
    let (mut app, _) = shader_screen();
    app.update();
    assert_eq!(shown_rows(&mut app), 11);
    press(&mut app, "Post tab");
    assert_eq!(shown_rows(&mut app), 8);
    press(&mut app, "Atmosphere tab");
    assert_eq!(shown_rows(&mut app), 7);
    for option in ["Horizon", "Clouds"] {
        assert!(named(&mut app, &format!("{option} shader row")).is_some());
    }
    press(&mut app, "Lighting tab");
    assert_eq!(shown_rows(&mut app), 11);
}

/// Switching categories transfers the selected border and label color in the same update.
#[test]
fn active_tab_highlight_follows_the_category() {
    let (mut app, _) = shader_screen();
    let style = |app: &mut App, name: &str| {
        let tab = named(app, name).expect("named shader tab");
        let world = app.world();
        let label = world
            .get::<Children>(tab)
            .and_then(|children| children.first())
            .copied()
            .expect("tab label");
        (
            *world.get::<BorderColor>(tab).expect("tab border"),
            *world.get::<TextColor>(label).expect("tab label color"),
        )
    };

    let selected = style(&mut app, "Lighting tab");
    let idle = style(&mut app, "Post tab");
    assert_ne!(selected.0, idle.0);
    assert_ne!(selected.1, idle.1);
    press(&mut app, "Post tab");
    assert_eq!(style(&mut app, "Post tab"), selected);
    assert_eq!(style(&mut app, "Lighting tab"), idle);
}

/// The lighting tab holds the shadow options and the light the voxel shaders add.
#[test]
fn lighting_tab_includes_local_shadows() {
    let (mut app, _) = shader_screen();
    app.update();
    for option in [
        "ShadowMapSize",
        "ShadowCascades",
        "SoftShadows",
        "TextureEmission",
        "AmbientModel",
        "Occlusion",
        "ColoredLight",
        "HeldLight",
        "LocalShadows",
        "CaveBrightness",
    ] {
        assert!(
            named(&mut app, &format!("{option} shader row")).is_some(),
            "{option}"
        );
    }
}

/// The water tab holds the water optics, caustics and reflections.
#[test]
fn water_tab_shows_three_rows() {
    let (mut app, _) = shader_screen();
    press(&mut app, "Water tab");
    assert_eq!(shown_rows(&mut app), 3);
    for option in ["WaterDetail", "WaterCaustics", "WaterReflections"] {
        assert!(
            named(&mut app, &format!("{option} shader row")).is_some(),
            "{option}"
        );
    }
}

/// The atmosphere tab steps light shafts like any other choice.
#[test]
fn atmosphere_tab_cycles_light_shafts() {
    let (mut app, window) = shader_screen();
    press(&mut app, "Atmosphere tab");
    let shafts = |app: &App| {
        app.world()
            .resource::<GameSettings>()
            .shaders
            .effective(ShaderProfile::High)
            .atmosphere
            .light_shafts
    };
    assert_eq!(shafts(&app), ShaftQuality::Low);
    click_named(
        &mut app,
        window,
        "LightShafts shader option",
        PointerButton::Secondary,
    );
    assert_eq!(shafts(&app), ShaftQuality::Off);
}

/// The shaders switch opens showing the state the settings screen showed, and follows it.
#[test]
fn shaders_switch_opens_in_its_current_state() {
    let (mut app, _) = shader_screen();
    let knob = |app: &mut App| {
        let switch = named(app, "Shaders setting").expect("shaders switch");
        let world = app.world();
        let children = world.get::<Children>(switch).expect("a knob");
        world.get::<Node>(children[0]).expect("knob node").left
    };
    assert_eq!(knob(&mut app), Val::Px(24.), "shaders are on");
    press(&mut app, "Shaders setting");
    app.update();
    assert_eq!(knob(&mut app), Val::Px(2.), "shaders are off");
}

/// The shaders switch renders classic and back; while off, the option rows do not change.
#[test]
fn shaders_toggle_switches_to_classic_and_back() {
    let (mut app, window) = shader_screen();
    press(&mut app, "Shaders setting");
    app.update();
    assert!(!app.world().resource::<GameSettings>().shaders.enabled);
    let rendered = |app: &App| {
        app.world()
            .resource::<GameSettings>()
            .shaders
            .rendered(ShaderProfile::High)
    };
    assert!(rendered(&app).classic);
    press(&mut app, "Post tab");
    click_named(
        &mut app,
        window,
        "AntiAliasing shader option",
        PointerButton::Primary,
    );
    assert_eq!(anti_aliasing(&app), AntiAliasing::Taa);
    assert!(!app.world().resource::<GameSettings>().shaders.custom);
    press(&mut app, "Shaders setting");
    app.update();
    assert!(app.world().resource::<GameSettings>().shaders.enabled);
    assert_eq!(rendered(&app), ShaderProfile::High.options());
}

/// While shaders are off the preset box and the reset button dim like the option values,
/// and brighten again with shaders on.
#[test]
fn preset_and_reset_dim_while_shaders_are_off() {
    let (mut app, _) = shader_screen();
    press(&mut app, "Post tab");
    let text_color = |app: &mut App, name: &str| {
        let parent = named(app, name).expect("named control");
        let world = app.world();
        let children = world.get::<Children>(parent).expect("a text child");
        *world.get::<TextColor>(children[0]).expect("text color")
    };
    let bright = text_color(&mut app, "ShaderPreset setting");
    press(&mut app, "Shaders setting");
    app.update();
    let value = named(&mut app, "AntiAliasing shader value").unwrap();
    let dim = *app.world().get::<TextColor>(value).unwrap();
    assert_ne!(dim, bright);
    assert_eq!(text_color(&mut app, "ShaderPreset setting"), dim);
    assert_eq!(text_color(&mut app, "Shader reset"), dim);
    press(&mut app, "Shaders setting");
    app.update();
    assert_eq!(text_color(&mut app, "ShaderPreset setting"), bright);
    assert_eq!(text_color(&mut app, "Shader reset"), bright);
}
