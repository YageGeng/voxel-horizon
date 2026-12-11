//! The animation roulette: a wheel of the worn model's extra animations, sub-wheels and config
//! buttons, eight slots a page clockwise from the top, with stop and lock in the middle; a
//! config button opens its panel of sliders, switches and options beside the wheel.

use bevy::prelude::*;
use bevy::ui_widgets::{
    Activate, Button as PressButton, SliderValue, ValueChange,
};
use typed_builder::TypedBuilder;
use voxel_assets::Translations;
use voxel_ysm::pack::ModelText;
use voxel_ysm::roulette::{ConfigForm, FormKind, Roulette, Slot};

use super::assets::AvatarAssets;
use super::rig::AvatarRoot;
use crate::menu::{InventoryMenu, MenuControls, Screen};
use crate::settings::Skin;
use crate::theme::{ACCENT, GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM, glass};
use crate::{CameraMode, GameSettings, LocalizedText};

/// Slots on one page of a wheel.
const PAGE: usize = 8;

/// Side of the square the wheel is drawn in, in pixels.
const WHEEL: f32 = 380.;

/// Distance from the wheel's centre to each slot's centre.
const RADIUS: f32 = 140.;

/// A slot's size.
const SLOT: Vec2 = Vec2::new(112., 44.);

/// Whether moving leaves an extra animation playing; Alt+L or the wheel's switch toggles it.
/// It lasts for the session and is not saved.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub struct ExtraLock(pub bool);

/// The open roulette: where in the wheels it is and which config panel shows.
#[derive(Component, Debug, TypedBuilder)]
pub(super) struct RouletteScreen {
    /// The sub-wheel shown; `None` for the top wheel.
    #[builder(default)]
    wheel: Option<String>,
    /// The wheels the shown one was entered from, innermost last.
    #[builder(default)]
    parents: Vec<Option<String>>,
    /// The page shown.
    #[builder(default)]
    page: usize,
    /// The config button whose panel shows.
    #[builder(default)]
    panel: Option<(Option<String>, Slot)>,
}

/// The part of the roulette rebuilt when it changes page, wheel or panel.
#[derive(Component)]
pub(super) struct RouletteBody;

/// An input of the roulette.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
pub(super) enum RouletteControl {
    /// Slot `n` of the page shown.
    Slot(usize),
    /// The previous page.
    Prev,
    /// The next page.
    Next,
    /// Stops the extra animation.
    Stop,
    /// Toggles the lock.
    Lock,
    /// Form `i` of the config panel: a slider or a switch.
    Form(usize),
    /// Option `j` of radio form `i`.
    Option(usize, usize),
    /// The value shown beside slider `i`.
    Value(usize),
}

impl RouletteScreen {
    /// The slots of the wheel shown, from the model's `roulette`.
    fn slots<'r>(&self, roulette: &'r Roulette) -> &'r [Slot] {
        match &self.wheel {
            Some(id) => roulette.wheels.get(id).map_or(&[], Vec::as_slice),
            None => &roulette.root,
        }
    }

    /// Z opens the wheel while playing and closes it again.
    pub(super) fn hotkey(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mode: Res<'_, CameraMode>,
        mut menu: ResMut<'_, InventoryMenu>,
        mut controls: MenuControls<'_, '_>,
        roots: Query<'_, '_, (), With<AvatarRoot>>,
        mut commands: Commands<'_, '_>,
    ) {
        if !keys.just_pressed(KeyCode::KeyZ) || *mode != CameraMode::Player {
            return;
        }
        if menu.screen() == Some(Screen::Roulette) {
            menu.close(&mut controls);
            return;
        }
        if !menu.accepts_game_input() || roots.is_empty() {
            return;
        }
        let overlay = GlassScreen::overlay(&mut commands, "Roulette")
            .insert((
                Self::builder().build(),
                children![(
                    RouletteBody,
                    Node {
                        align_items: AlignItems::Center,
                        column_gap: px(24),
                        ..default()
                    },
                )],
            ))
            .id();
        menu.open_with(&mut controls, Screen::Roulette, overlay);
        tracing::info!("opened the animation roulette");
    }

    /// Closes the wheel when another model is put on, so none of the old model's slots or
    /// config forms act on the new one.
    pub(super) fn close_on_swap(
        mut menu: ResMut<'_, InventoryMenu>,
        mut controls: MenuControls<'_, '_>,
    ) {
        if menu.screen() == Some(Screen::Roulette) {
            tracing::info!("closing the roulette: the player model changed");
            menu.close(&mut controls);
        }
    }

    /// Alt+L toggles the lock while playing.
    pub(super) fn lock_hotkey(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mut lock: ResMut<'_, ExtraLock>,
    ) {
        let alt = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
        if alt && keys.just_pressed(KeyCode::KeyL) {
            lock.0 = !lock.0;
            tracing::info!("extra animation lock {}", lock.0);
        }
    }

    /// A language change redraws an open wheel even when its page and controls stay put.
    pub(super) fn locale_changed(
        settings: Res<'_, GameSettings>,
        translations: Res<'_, Translations>,
        mut last: Local<'_, String>,
    ) -> bool {
        let locale = settings.locale(&translations);
        if locale == *last {
            return false;
        }
        locale.clone_into(&mut last);
        true
    }

    /// Draws the page of the wheel shown, and the config panel if one is open.
    pub(super) fn rebuild(
        screens: Query<'_, '_, &Self>,
        settings: Res<'_, GameSettings>,
        translations: Res<'_, Translations>,
        bodies: Query<'_, '_, Entity, With<RouletteBody>>,
        roots: Query<'_, '_, &AvatarRoot>,
        mut commands: Commands<'_, '_>,
    ) {
        let (Ok(screen), Ok(body), Some(root)) =
            (screens.single(), bodies.single(), roots.iter().next())
        else {
            return;
        };
        let locale = settings.locale(&translations);
        let language = root.pack.languages.select(locale);
        let back = translations.text(locale, "roulette.back");
        commands.entity(body).despawn_children();
        let roulette = &root.pack.roulette;
        let slots = screen.slots(roulette);
        let pages = slots.len().div_ceil(PAGE).max(1);
        let page = screen.page.min(pages - 1);
        let wheel = commands
            .spawn((
                Node {
                    width: px(WHEEL),
                    height: px(WHEEL),
                    border_radius: BorderRadius::MAX,
                    border: UiRect::all(px(1)),
                    ..default()
                },
                glass(24.),
                ChildOf(body),
            ))
            .id();
        let shown = slots.iter().skip(page * PAGE).take(PAGE);
        for (n, slot) in shown.enumerate() {
            let text = roulette.slot_text(
                screen.wheel.as_deref(),
                slot,
                language,
                back,
            );
            Self::slot(&mut commands, wheel, n, slot, text);
        }
        Self::centre(&mut commands, wheel);
        if pages > 1 {
            for (control, side, text, name) in [
                (RouletteControl::Prev, -1., "‹", "Roulette prev"),
                (RouletteControl::Next, 1., "›", "Roulette next"),
            ] {
                let centre = WHEEL / 2. + side * (WHEEL / 2. + 28.);
                commands.spawn((
                    PressButton,
                    control,
                    Name::new(name),
                    Skin::Field,
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(centre - 18.),
                        top: px(WHEEL / 2. - 18.),
                        width: px(36),
                        height: px(36),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::MAX,
                        ..default()
                    },
                    ChildOf(wheel),
                    children![(
                        Text::new(text),
                        TextFont::from_font_size(20.),
                        TextColor(TEXT_BRIGHT),
                        Pickable::IGNORE,
                    )],
                ));
            }
        }
        if let Some((origin, slot)) = &screen.panel
            && let Some(button) =
                slot.button_id().and_then(|id| roulette.buttons.get(id))
        {
            Self::panel(
                &mut commands,
                body,
                roulette.slot_text(origin.as_deref(), slot, language, back),
                &button.forms,
                language,
            );
        }
    }

    /// Spawns slot `n` of the page on `wheel`, clockwise from the top.
    fn slot(
        commands: &mut Commands<'_, '_>,
        wheel: Entity,
        n: usize,
        slot: &Slot,
        text: &str,
    ) {
        #[expect(clippy::cast_precision_loss, reason = "n is below eight")]
        let angle = n as f32 * std::f32::consts::TAU / PAGE as f32;
        let centre = Vec2::splat(WHEEL / 2.)
            + Vec2::new(angle.sin(), -angle.cos()) * RADIUS;
        let corner = centre - SLOT / 2.;
        let row = commands
            .spawn((
                PressButton,
                RouletteControl::Slot(n),
                Name::new(format!("Roulette slot {n}")),
                Skin::Field,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(corner.x),
                    top: px(corner.y),
                    width: px(SLOT.x),
                    height: px(SLOT.y),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    padding: UiRect::horizontal(px(6)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                ChildOf(wheel),
            ))
            .id();
        let label = |color| {
            (
                TextFont::from_font_size(13.),
                TextColor(color),
                TextLayout::new(Justify::Center, LineBreak::WordBoundary),
                Pickable::IGNORE,
                ChildOf(row),
            )
        };
        let (name, color) = match slot {
            Slot::Animation { .. } => (text.to_owned(), TEXT_BRIGHT),
            Slot::Wheel { .. } => (format!("{text} ›"), ACCENT),
            Slot::Button { .. } | Slot::ButtonAlias { .. } => {
                (text.to_owned(), ACCENT)
            },
            Slot::Return => (text.to_owned(), TEXT),
        };
        commands.spawn((Text::new(name), label(color)));
    }

    /// Spawns the stop button and the lock switch in the middle of `wheel`.
    fn centre(commands: &mut Commands<'_, '_>, wheel: Entity) {
        let centre = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(WHEEL / 2. - 80.),
                    top: px(WHEEL / 2. - 40.),
                    width: px(160),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: px(8),
                    ..default()
                },
                ChildOf(wheel),
            ))
            .id();
        let stop = Skin::button(commands, "roulette.stop")
            .insert((RouletteControl::Stop, Name::new("Roulette stop")))
            .id();
        let lock = commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(8),
                    ..default()
                },
                children![(
                    LocalizedText("roulette.lock"),
                    TextFont::from_font_size(13.),
                    TextColor(TEXT),
                )],
            ))
            .id();
        let switch = Skin::switch(
            commands,
            (RouletteControl::Lock, Name::new("Roulette lock")),
        );
        // The settings' wrapper lines switches up in a wide column; here it hugs the switch.
        commands.entity(switch).insert(Node::default());
        commands.entity(lock).add_child(switch);
        commands.entity(centre).add_children(&[stop, lock]);
    }

    /// Spawns the panel of config button `name` and its `forms` beside the wheel in `body`.
    fn panel(
        commands: &mut Commands<'_, '_>,
        body: Entity,
        name: &str,
        forms: &[ConfigForm],
        language: ModelText<'_>,
    ) {
        let panel = commands
            .spawn((
                Name::new("Config panel"),
                Node {
                    width: px(340),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(6),
                    padding: UiRect::all(px(16)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                glass(24.),
                ChildOf(body),
                children![(
                    Text::new(name.to_owned()),
                    TextFont::from_font_size(17.),
                    TextColor(TEXT_BRIGHT),
                )],
            ))
            .id();
        for (i, form) in forms.iter().enumerate() {
            let key = &form.language_key;
            let title = language.text(&format!("{key}.title"), &form.title);
            let description =
                language.text(&format!("{key}.description"), &form.description);
            commands.spawn((
                Text::new(title),
                TextFont::from_font_size(14.),
                TextColor(TEXT),
                Node {
                    margin: UiRect::top(px(6)),
                    ..default()
                },
                ChildOf(panel),
            ));
            if !description.is_empty() {
                commands.spawn((
                    Text::new(description),
                    TextFont::from_font_size(12.),
                    TextColor(TEXT_DIM),
                    ChildOf(panel),
                ));
            }
            let name = Name::new(format!("Config form {i}"));
            let input =
                match &form.kind {
                    FormKind::Range { step, min, max } => Skin::slider(
                        commands,
                        (RouletteControl::Form(i), name),
                        RouletteControl::Value(i),
                        *min..=*max,
                        *step,
                    ),
                    FormKind::Checkbox => {
                        Skin::switch(commands, (RouletteControl::Form(i), name))
                    },
                    FormKind::Radio { options, .. } => {
                        let row = commands
                            .spawn(Node {
                                flex_wrap: FlexWrap::Wrap,
                                column_gap: px(6),
                                row_gap: px(6),
                                ..default()
                            })
                            .id();
                        for (j, (label, _)) in options.iter().enumerate() {
                            commands.spawn((
                                PressButton,
                                RouletteControl::Option(i, j),
                                Name::new(format!("Config option {i} {j}")),
                                Skin::Entry(false),
                                Node {
                                    padding: UiRect::axes(px(10), px(4)),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    ..default()
                                },
                                ChildOf(row),
                                children![(
                                    Text::new(language.text(
                                        &format!("{key}.labels.{j}"),
                                        label
                                    )),
                                    TextFont::from_font_size(13.),
                                    TextColor(TEXT_BRIGHT),
                                    Pickable::IGNORE,
                                )],
                            ));
                        }
                        row
                    },
                };
            commands.entity(panel).add_child(input);
        }
    }

    /// Applies a press: plays, opens a wheel, a page or a panel, stops, locks, flips a switch
    /// or picks an option.
    pub(super) fn activate(
        event: On<'_, '_, Activate>,
        controls: Query<'_, '_, &RouletteControl>,
        mut ctx: RouletteContext<'_, '_>,
    ) {
        let RouletteContext {
            screens,
            roots,
            lock,
            config,
            menu,
            controls: menu_controls,
        } = &mut ctx;
        let (Ok(&control), Ok(mut screen), Some(mut root)) = (
            controls.get(event.entity),
            screens.single_mut(),
            roots.iter_mut().next(),
        ) else {
            return;
        };
        let pack = std::sync::Arc::clone(&root.pack);
        let roulette = &pack.roulette;
        match control {
            RouletteControl::Slot(n) => {
                let index = screen.page * PAGE + n;
                match screen.slots(roulette).get(index) {
                    Some(Slot::Animation { name, .. }) => {
                        if !root.animator.play_extra(name) {
                            tracing::warn!(
                                "the model has no animation {}",
                                name
                            );
                        }
                        menu.close(menu_controls);
                    },
                    Some(Slot::Wheel { id, .. }) => {
                        let wheel = screen.wheel.replace(id.clone());
                        screen.parents.push(wheel);
                        screen.page = 0;
                    },
                    Some(Slot::Return) => {
                        screen.wheel = screen.parents.pop().flatten();
                        screen.page = 0;
                    },
                    Some(
                        slot @ (Slot::Button { .. } | Slot::ButtonAlias { .. }),
                    ) => {
                        screen.panel =
                            Some((screen.wheel.clone(), slot.clone()));
                    },
                    None => {},
                }
            },
            RouletteControl::Prev => {
                screen.page = screen.page.saturating_sub(1)
            },
            RouletteControl::Next => {
                let pages = screen.slots(roulette).len().div_ceil(PAGE);
                screen.page = (screen.page + 1).min(pages.saturating_sub(1));
            },
            RouletteControl::Stop => root.animator.stop_extra(),
            RouletteControl::Lock => lock.0 = !lock.0,
            RouletteControl::Form(i) => {
                if let Some(form) = screen.form(roulette, i)
                    && let FormKind::Checkbox = form.kind
                {
                    let on =
                        root.animator.variable(&form.var).unwrap_or(0.) != 0.;
                    root.animator
                        .set_variable(&form.var, f32::from(u8::from(!on)));
                    config.save(&root, form);
                }
            },
            RouletteControl::Option(i, j) => {
                if let Some(form) = screen.form(roulette, i)
                    && let FormKind::Radio { options, .. } = &form.kind
                    && let Some((_, program)) = options.get(j)
                {
                    root.animator.run(program);
                    config.save(&root, form);
                }
            },
            RouletteControl::Value(_) => {},
        }
    }

    /// Form `i` of the panel shown.
    fn form<'r>(
        &self,
        roulette: &'r Roulette,
        i: usize,
    ) -> Option<&'r ConfigForm> {
        let button =
            roulette.buttons.get(self.panel.as_ref()?.1.button_id()?)?;
        button.forms.get(i)
    }

    /// Stores a slider's new value in its variable.
    pub(super) fn slide(
        event: On<'_, '_, ValueChange<f32>>,
        controls: Query<'_, '_, &RouletteControl>,
        screens: Query<'_, '_, &Self>,
        mut roots: Query<'_, '_, &mut AvatarRoot>,
        mut config: ConfigStore<'_>,
    ) {
        let (Ok(&RouletteControl::Form(i)), Ok(screen), Some(mut root)) = (
            controls.get(event.source),
            screens.single(),
            roots.iter_mut().next(),
        ) else {
            return;
        };
        let pack = std::sync::Arc::clone(&root.pack);
        if let Some(form) = screen.form(&pack.roulette, i)
            && let FormKind::Range { .. } = form.kind
        {
            root.animator.set_variable(&form.var, event.value);
            config.save(&root, form);
        }
    }

    /// Shows the lock, and each form's current value: sliders, switches and the chosen
    /// option.
    pub(super) fn sync(
        lock: Res<'_, ExtraLock>,
        screens: Query<'_, '_, &Self>,
        roots: Query<'_, '_, &AvatarRoot>,
        mut parts: Query<'_, '_, ControlParts>,
        mut commands: Commands<'_, '_>,
    ) {
        let (Ok(screen), Some(root)) = (screens.single(), roots.iter().next())
        else {
            return;
        };
        let roulette = &root.pack.roulette;
        let value = |i| {
            let var = &screen.form(roulette, i)?.var;
            Some(root.animator.variable(var).unwrap_or(0.))
        };
        for (entity, control, slider, skin, text) in &mut parts {
            match (*control, slider, skin, text) {
                (RouletteControl::Lock, _, Some(mut skin), _) => {
                    skin.set_if_neq(Skin::Switch(lock.0));
                },
                (RouletteControl::Form(i), Some(slider), ..) => {
                    if let Some(wanted) = value(i)
                        && (slider.0 - wanted).abs() > f32::EPSILON
                    {
                        commands.entity(entity).insert(SliderValue(wanted));
                    }
                },
                (RouletteControl::Form(i), None, Some(mut skin), _) => {
                    skin.set_if_neq(Skin::Switch(
                        value(i).is_some_and(|v| v != 0.),
                    ));
                },
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "option indices are small"
                )]
                (RouletteControl::Option(i, j), _, Some(mut skin), _) => {
                    skin.set_if_neq(Skin::Entry(
                        value(i).is_some_and(|v| (v - j as f32).abs() < 0.5),
                    ));
                },
                (RouletteControl::Value(i), _, _, Some(mut text)) => {
                    if let Some(value) = value(i) {
                        let shown = format!("{value:.2}");
                        if text.0 != shown {
                            text.0 = shown;
                        }
                    }
                },
                _ => {},
            }
        }
    }
}

/// The parts of a roulette control its current value shows in: a slider's position, a
/// switch's or option's state, or a value label's text.
type ControlParts = (
    Entity,
    &'static RouletteControl,
    Option<&'static SliderValue>,
    Option<&'static mut Skin>,
    Option<&'static mut Text>,
);

/// What a press on the roulette reads and changes.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct RouletteContext<'w, 's> {
    /// The open roulette.
    screens: Query<'w, 's, &'static mut RouletteScreen>,
    /// The worn avatar.
    roots: Query<'w, 's, &'static mut AvatarRoot>,
    /// The lock.
    lock: ResMut<'w, ExtraLock>,
    /// Where config values are saved.
    config: ConfigStore<'w>,
    /// The menu, which an animation slot closes.
    menu: ResMut<'w, InventoryMenu>,
    /// The pointer and cursor the menu gives back.
    controls: MenuControls<'w, 's>,
}

/// Where config values are saved: the settings, under the worn model's id.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct ConfigStore<'w> {
    /// The worn model's rig, for its id.
    assets: Res<'w, AvatarAssets>,
    /// The settings holding the values.
    settings: ResMut<'w, GameSettings>,
}

impl ConfigStore<'_> {
    /// Saves the current value of every variable `form` of `root`'s model may change.
    fn save(&mut self, root: &AvatarRoot, form: &ConfigForm) {
        let Some(rig) = &self.assets.rig else {
            return;
        };
        let values = form.writes().filter_map(|var| {
            Some((var.to_owned(), root.animator.variable(var)?))
        });
        self.settings
            .avatar
            .configs
            .entry(rig.id.clone())
            .or_default()
            .extend(values);
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};
    use voxel_ysm::{controller::Animator, pack::Pack, roulette::ConfigButton};

    use super::*;

    /// Reordering parsed slots and inserting new actions preserves the visible text and click target.
    #[test]
    fn reordered_and_manual_slots_render_and_open_their_own_panel() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/ysm/default");
        let (mut pack, _) = Pack::read_dir(&dir).unwrap();
        pack.roulette.root.swap(0, 1);
        pack.roulette.root.insert(
            0,
            Slot::Button {
                id: "manual".into(),
            },
        );
        pack.roulette.buttons.insert(
            "manual".into(),
            ConfigButton {
                name: "Manual panel".into(),
                forms: Vec::new(),
            },
        );
        pack.roulette.root.insert(
            1,
            Slot::Animation {
                name: "manual_wave".into(),
                label: "Manual wave".into(),
            },
        );
        let pack = Arc::new(pack);
        let mut app = App::new();
        app.init_resource::<GameSettings>()
            .init_resource::<Translations>()
            .init_resource::<ExtraLock>()
            .init_resource::<InventoryMenu>()
            .insert_resource(AvatarAssets { rig: None })
            .add_observer(RouletteScreen::activate)
            .add_systems(Update, RouletteScreen::rebuild);
        app.world_mut().spawn(AvatarRoot {
            animator: Animator::new(Arc::clone(&pack), 0),
            pack,
            bones: Vec::new(),
        });
        app.world_mut().spawn(RouletteScreen::builder().build());
        app.world_mut().spawn(RouletteBody);
        app.update();
        let world = app.world_mut();
        let mut controls =
            world.query::<(Entity, &RouletteControl, &Children)>();
        let mut seen = [false; 4];
        let mut button = None;
        for (entity, control, children) in controls.iter(world) {
            if let RouletteControl::Slot(i @ 0..=3) = *control {
                seen[i] = true;
                let label = world.get::<Text>(children[0]).unwrap();
                assert_eq!(
                    label.0,
                    ["Manual panel", "Manual wave", "Wave", "Settings"][i]
                );
                if i == 0 {
                    button = Some(entity);
                }
            }
        }
        assert_eq!(seen, [true; 4]);
        world.trigger(Activate {
            entity: button.expect("manual slot has a clickable entity"),
        });
        app.update();
        let world = app.world_mut();
        let mut panels = world.query::<(&Name, &Children)>();
        let (_, children) = panels
            .iter(world)
            .find(|(name, _)| name.as_str() == "Config panel")
            .unwrap();
        assert_eq!(world.get::<Text>(children[0]).unwrap().0, "Manual panel");
    }
}
