//! The animation roulette: a wheel of the worn model's extra animations, sub-wheels and config
//! buttons, eight slots a page clockwise from the top, with stop and lock in the middle; a
//! config button opens its panel of sliders, switches and options beside the wheel.

use std::f32::consts::TAU;
use std::fmt::Write;

use bevy::ecs::system::SystemParam;
use bevy::picking::events::{
    PointerClick, PointerEvent, PointerMove, PointerOut, PointerOver,
};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;
use bevy::ui::ComputedUiTargetCamera;
use bevy::ui_render::prelude::{MaterialNode, UiMaterial};
use bevy::ui_widgets::{
    Activate, Button as PressButton, SliderValue, ValueChange,
};
use typed_builder::TypedBuilder;
use voxel_assets::Translations;
use voxel_ui::theme::{
    ACCENT, DIVIDER, EDGE_STRONG, FIELD_HOVER, GlassScreen, PANEL,
    SURFACE_RAISED, TEXT, TEXT_BRIGHT, TEXT_DIM, panel,
};
use voxel_ui::{GameSettings, LocalizedText, Skin};
use voxel_ysm::pack::ModelText;
use voxel_ysm::roulette::{ConfigForm, FormKind, Roulette, Slot};

use super::LocalAvatar;
use super::rig::{AvatarRoot, HasAvatar};
use voxel_player::{
    CameraMode, InventoryMenu, LocalPlayer, MenuControls, Screen,
};

const ROULETTE_SCREEN: Screen = Screen::Modal("roulette");

/// Slots on one page of a wheel.
const PAGE: usize = 8;

/// Side of the square the wheel is drawn in, in pixels.
const WHEEL: f32 = 420.;

/// Inner and outer sector radii, as fractions of the wheel's side.
const INNER_RATIO: f32 = 0.225;
const OUTER_RATIO: f32 = 0.49;

/// Distance from the wheel's centre to each slot's centre.
const LABEL_RADIUS: f32 = 150.;

/// A slot label's size.
const SLOT: Vec2 = Vec2::new(112., 44.);

/// The colors and sector state read by the wheel's fragment shader.
#[derive(AsBindGroup, Asset, Clone, Debug, TypePath, TypedBuilder)]
pub(super) struct RouletteWheelMaterial {
    #[uniform(0)]
    base_color: LinearRgba,
    #[uniform(0)]
    hover_color: LinearRgba,
    #[uniform(0)]
    active_color: LinearRgba,
    #[uniform(0)]
    hub_color: LinearRgba,
    #[uniform(0)]
    border_color: LinearRgba,
    #[uniform(0)]
    accent_color: LinearRgba,
    /// Sector count, hovered sector, active sector, and inner radius ratio.
    #[uniform(0)]
    params: Vec4,
}

impl UiMaterial for RouletteWheelMaterial {
    /// Loads the pixel-space wheel shader through Bevy's UI material pipeline.
    fn fragment_shader() -> ShaderRef {
        "shaders/roulette_wheel.wesl".into()
    }
}

/// The sector count of a single wheel page.
#[derive(Component)]
struct RouletteWheel {
    count: usize,
}

/// The layout data needed to map pointer positions to a wheel.
type WheelTarget<'a> = (
    &'a RouletteWheel,
    &'a ComputedNode,
    &'a UiGlobalTransform,
    &'a ComputedUiTargetCamera,
);

/// The hit target and its optional rendering material.
type WheelHoverTarget<'a> = (
    WheelTarget<'a>,
    Option<&'a MaterialNode<RouletteWheelMaterial>>,
);

impl RouletteWheel {
    /// Finds the sector at a wheel-local offset in physical pixels.
    fn sector_at(delta: Vec2, count: usize, wheel_size: f32) -> Option<usize> {
        let radius = delta.length();
        if count == 0
            || wheel_size <= 0.
            || !(wheel_size * INNER_RATIO..=wheel_size * OUTER_RATIO)
                .contains(&radius)
        {
            return None;
        }
        // Match the shader's clockwise angle and half-sector shift around the top.
        let angle = delta.x.atan2(-delta.y).rem_euclid(TAU);
        #[expect(
            clippy::cast_precision_loss,
            reason = "one page has at most eight sectors"
        )]
        let step = TAU / count as f32;
        let shifted = (angle + 0.5 * step).rem_euclid(TAU);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the shifted angle yields a nonnegative sector index"
        )]
        let index = (shifted / step).floor() as usize;
        Some(index % count)
    }

    /// Converts pointer coordinates into the UI camera's physical viewport space.
    fn pointer_sector(
        (wheel, node, transform, target): WheelTarget<'_>,
        position: Vec2,
        cameras: &Query<'_, '_, &Camera>,
    ) -> Option<usize> {
        let position = target
            .get()
            .and_then(|entity| cameras.get(entity).ok())
            .map_or(position, |camera| {
                let scale = camera.target_scaling_factor().unwrap_or(1.);
                let origin = camera
                    .physical_viewport_rect()
                    .map_or(Vec2::ZERO, |viewport| viewport.min.as_vec2());
                position * scale - origin
            });
        let offset = node.normalize_point(*transform, position)? * node.size();
        Self::sector_at(offset, wheel.count, node.size().min_element())
    }

    /// Highlights a wedge as the pointer enters or moves across the wheel.
    fn hover<E: PointerEvent>(
        event: On<'_, '_, E>,
        targets: Query<'_, '_, WheelHoverTarget<'static>>,
        cameras: Query<'_, '_, &Camera>,
        materials: Option<ResMut<'_, Assets<RouletteWheelMaterial>>>,
    ) {
        if let Ok((target, Some(node))) =
            targets.get(event.event().event_target())
            && let Some(mut materials) = materials
        {
            let sector = Self::pointer_sector(
                target,
                event.pointer().position,
                &cameras,
            );
            Self::set_hover(node, &mut materials, sector);
        }
    }

    /// Clears the highlight when the pointer leaves the wheel's picking surface.
    fn out(
        event: On<'_, '_, PointerOut>,
        wheels: Query<
            '_,
            '_,
            Option<&MaterialNode<RouletteWheelMaterial>>,
            With<Self>,
        >,
        materials: Option<ResMut<'_, Assets<RouletteWheelMaterial>>>,
    ) {
        if let Ok(Some(node)) = wheels.get(event.entity)
            && let Some(mut materials) = materials
        {
            Self::set_hover(node, &mut materials, None);
        }
    }

    /// Updates the material only when the hovered sector changes.
    fn set_hover(
        node: &MaterialNode<RouletteWheelMaterial>,
        materials: &mut Assets<RouletteWheelMaterial>,
        sector: Option<usize>,
    ) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "one page has at most eight sectors"
        )]
        let index = sector.map_or(-1., |index| index as f32);
        // Bevy emits a modified event only when this guard is mutably dereferenced.
        if let Some(mut material) = materials.get_mut(&node.0)
            && (material.params.y - index).abs() > 0.5
        {
            material.params.y = index;
        }
    }

    /// Routes primary sector clicks through the same action as a direct slot activation.
    fn click(
        event: On<'_, '_, PointerClick>,
        targets: Query<'_, '_, (WheelTarget<'static>, &Children)>,
        cameras: Query<'_, '_, &Camera>,
        controls: Query<'_, '_, &RouletteControl>,
        mut commands: Commands<'_, '_>,
    ) {
        if event.button == PointerButton::Primary
            && let Ok((target, children)) = targets.get(event.entity)
            && let Some(index) =
                Self::pointer_sector(target, event.pointer.position, &cameras)
            && let Some(entity) = children.iter().find(|&entity| {
                controls.get(entity) == Ok(&RouletteControl::Slot(index))
            })
        {
            tracing::debug!("activated animation roulette sector {}", index);
            commands.trigger(Activate { entity });
        }
    }
}

/// Commands and material assets used to draw a roulette page.
#[derive(SystemParam)]
pub(super) struct RouletteView<'w, 's> {
    commands: Commands<'w, 's>,
    materials: Option<ResMut<'w, Assets<RouletteWheelMaterial>>>,
}

impl RouletteView<'_, '_> {
    /// Spawns the wheel surface and connects the pointer observers.
    fn wheel(
        &mut self,
        body: Entity,
        count: usize,
        paged: bool,
        active: Option<usize>,
    ) -> Entity {
        #[expect(
            clippy::cast_precision_loss,
            reason = "one page has at most eight sectors"
        )]
        let material = self.materials.as_deref_mut().map(|materials| {
            materials.add(
                RouletteWheelMaterial::builder()
                    .base_color(PANEL.into())
                    .hover_color(SURFACE_RAISED.into())
                    .active_color(FIELD_HOVER.into())
                    .hub_color(PANEL.into())
                    .border_color(EDGE_STRONG.into())
                    .accent_color(ACCENT.into())
                    .params(Vec4::new(
                        count as f32,
                        -1.,
                        active.map_or(-1., |index| index as f32),
                        INNER_RATIO,
                    ))
                    .build(),
            )
        });
        let mut wheel = self.commands.spawn((
            Name::new("Roulette wheel"),
            Node {
                width: px(WHEEL),
                height: px(WHEEL),
                flex_shrink: 0.,
                // Absolute page arrows need clearance beside the config panel.
                margin: UiRect::horizontal(px(if paged { 48. } else { 0. })),
                ..default()
            },
            RouletteWheel { count },
            Pickable::default(),
            ChildOf(body),
        ));
        if let Some(material) = material {
            wheel.insert(MaterialNode(material));
        }
        wheel
            .observe(RouletteWheel::hover::<PointerOver>)
            .observe(RouletteWheel::hover::<PointerMove>)
            .observe(RouletteWheel::out)
            .observe(RouletteWheel::click)
            .id()
    }
}

/// Whether moving leaves an extra animation playing; Alt+L or the wheel's switch toggles it.
/// It lasts for the session and is not saved.
#[derive(Clone, Copy, Component, Debug, Default, Eq, PartialEq)]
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
        roots: Query<'_, '_, (), (With<AvatarRoot>, With<LocalAvatar>)>,
        mut commands: Commands<'_, '_>,
    ) {
        if !keys.just_pressed(KeyCode::KeyZ) || *mode != CameraMode::Player {
            return;
        }
        if menu.screen() == Some(ROULETTE_SCREEN) {
            menu.close(&mut controls);
            return;
        }
        if !menu.accepts_game_input() || roots.single().is_err() {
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
        menu.open_with(&mut controls, ROULETTE_SCREEN, overlay);
        tracing::info!("opened the animation roulette");
    }

    /// Closes the wheel when another model is put on, so none of the old model's slots or
    /// config forms act on the new one.
    pub(super) fn close_on_swap(
        mut menu: ResMut<'_, InventoryMenu>,
        mut controls: MenuControls<'_, '_>,
    ) {
        if menu.screen() == Some(ROULETTE_SCREEN) {
            tracing::info!("closing the roulette: the player model changed");
            menu.close(&mut controls);
        }
    }

    /// Alt+L toggles the lock while playing.
    pub(super) fn lock_hotkey(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mut locks: Query<'_, '_, &mut ExtraLock, With<LocalPlayer>>,
    ) {
        let alt = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
        if alt
            && keys.just_pressed(KeyCode::KeyL)
            && let Ok(mut lock) = locks.single_mut()
        {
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
        roots: Query<'_, '_, &AvatarRoot, With<LocalAvatar>>,
        mut view: RouletteView<'_, '_>,
    ) {
        let (Ok(screen), Ok(body), Ok(root)) =
            (screens.single(), bodies.single(), roots.single())
        else {
            return;
        };
        let locale = settings.locale(&translations);
        let language = root.pack.languages.select(locale);
        let back = translations.text(locale, "roulette.back");
        view.commands.entity(body).despawn_children();
        let roulette = &root.pack.roulette;
        let slots = screen.slots(roulette);
        let pages = slots.len().div_ceil(PAGE).max(1);
        let page = screen.page.min(pages - 1);
        let shown = slots.chunks(PAGE).nth(page).unwrap_or_default();
        let count = shown.len();
        // Only a slot in the current wheel and page can own the active highlight.
        let active = screen.panel.as_ref().and_then(|(origin, slot)| {
            (origin == &screen.wheel)
                .then(|| shown.iter().position(|shown| shown == slot))
                .flatten()
        });
        let wheel = view.wheel(body, count, pages > 1, active);
        let commands = &mut view.commands;
        for (n, slot) in shown.iter().enumerate() {
            let text = roulette.slot_text(
                screen.wheel.as_deref(),
                slot,
                language,
                back,
            );
            Self::slot(commands, wheel, n, count, slot, text);
        }
        Self::centre(commands, wheel);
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
                commands,
                body,
                roulette.slot_text(origin.as_deref(), slot, language, back),
                &button.forms,
                language,
            );
        }
    }

    /// Centers slot `n`'s label in its sector and leaves picking to the wheel.
    fn slot(
        commands: &mut Commands<'_, '_>,
        wheel: Entity,
        n: usize,
        count: usize,
        slot: &Slot,
        text: &str,
    ) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "one page has at most eight sectors"
        )]
        let angle = n as f32 * TAU / count as f32;
        let centre = Vec2::splat(WHEEL / 2.)
            + Vec2::new(angle.sin(), -angle.cos()) * LABEL_RADIUS;
        let corner = centre - SLOT / 2.;
        let row = commands
            .spawn((
                RouletteControl::Slot(n),
                Name::new(format!("Roulette slot {n}")),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(corner.x),
                    top: px(corner.y),
                    width: px(SLOT.x),
                    height: px(SLOT.y),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    padding: UiRect::horizontal(px(6)),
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
            Slot::Return => (text.to_owned(), TEXT_DIM),
        };
        commands.spawn((Text::new(name), label(color)));
    }

    /// Spawns the stop button and the lock switch in the middle of `wheel`.
    fn centre(commands: &mut Commands<'_, '_>, wheel: Entity) {
        let centre = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(WHEEL / 2. - 70.),
                    top: px(WHEEL / 2. - 32.),
                    width: px(140),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: px(8),
                    ..default()
                },
                ChildOf(wheel),
            ))
            .id();
        let stop = Skin::button_sized(
            commands,
            Skin::Secondary,
            "roulette.stop",
            88.,
            28.,
        )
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
        let switch = Skin::switch_inline(
            commands,
            (RouletteControl::Lock, Name::new("Roulette lock")),
        );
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
                    width: px(360),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(6),
                    padding: UiRect::all(px(16)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(10)),
                    ..default()
                },
                panel(),
                ChildOf(body),
                children![
                    (
                        Text::new(name.to_owned()),
                        TextFont::from_font_size(17.),
                        TextColor(TEXT_BRIGHT),
                    ),
                    (
                        Node {
                            height: px(1),
                            margin: UiRect::vertical(px(4)),
                            ..default()
                        },
                        BackgroundColor(DIVIDER),
                    ),
                ],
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
                                    border_radius: BorderRadius::all(px(6)),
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
            locks,
            config,
            menu,
            controls: menu_controls,
        } = &mut ctx;
        let (Ok(&control), Ok(mut screen), Ok(mut root)) = (
            controls.get(event.entity),
            screens.single_mut(),
            roots.single_mut(),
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
            RouletteControl::Lock => {
                if let Ok(mut lock) = locks.single_mut() {
                    lock.0 = !lock.0;
                    tracing::info!("extra animation lock {}", lock.0);
                }
            },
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
        mut roots: Query<'_, '_, &mut AvatarRoot, With<LocalAvatar>>,
        mut config: ConfigStore<'_, '_>,
    ) {
        let (Ok(&RouletteControl::Form(i)), Ok(screen), Ok(mut root)) = (
            controls.get(event.source),
            screens.single(),
            roots.single_mut(),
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
        locks: Query<'_, '_, &ExtraLock, With<LocalPlayer>>,
        screens: Query<'_, '_, &Self>,
        roots: Query<'_, '_, &AvatarRoot, With<LocalAvatar>>,
        mut parts: Query<'_, '_, ControlParts>,
        mut commands: Commands<'_, '_>,
        mut formatted: Local<'_, String>,
    ) {
        let (Ok(screen), Ok(root)) = (screens.single(), roots.single()) else {
            return;
        };
        let locked = locks.single().is_ok_and(|lock| lock.0);
        let roulette = &root.pack.roulette;
        let value = |i| {
            let var = &screen.form(roulette, i)?.var;
            Some(root.animator.variable(var).unwrap_or(0.))
        };
        for (entity, control, slider, skin, text) in &mut parts {
            match (*control, slider, skin, text) {
                (RouletteControl::Lock, _, Some(mut skin), _) => {
                    skin.set_if_neq(Skin::Switch(locked));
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
                        // Reuse one buffer across labels and frames; writing into a String is infallible.
                        formatted.clear();
                        let _ = write!(&mut *formatted, "{value:.2}");
                        if text.0 != *formatted {
                            text.0.clone_from(&formatted);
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
    roots: Query<'w, 's, &'static mut AvatarRoot, With<LocalAvatar>>,
    /// The local player's lock.
    locks: Query<'w, 's, &'static mut ExtraLock, With<LocalPlayer>>,
    /// Where config values are saved.
    config: ConfigStore<'w, 's>,
    /// The menu, which an animation slot closes.
    menu: ResMut<'w, InventoryMenu>,
    /// The pointer and cursor the menu gives back.
    controls: MenuControls<'w, 's>,
}

/// Where config values are saved: the settings, under the worn model's id.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct ConfigStore<'w, 's> {
    /// The model the local player is wearing.
    worn: Query<'w, 's, &'static HasAvatar, With<LocalPlayer>>,
    /// The settings holding the values.
    settings: ResMut<'w, GameSettings>,
}

impl ConfigStore<'_, '_> {
    /// Saves the current value of every variable `form` of `root`'s model may change.
    fn save(&mut self, root: &AvatarRoot, form: &ConfigForm) {
        let Ok(worn) = self.worn.single() else {
            return;
        };
        let values = form.writes().filter_map(|var| {
            Some((var.to_owned(), root.animator.variable(var)?))
        });
        self.settings
            .avatar
            .configs
            .entry(worn.model.clone())
            .or_default()
            .extend(values);
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use bevy::camera::NormalizedRenderTarget;
    use bevy::picking::backend::HitData;
    use bevy::picking::events::Pointer;
    use bevy::picking::pointer::{Location, PointerId};
    use voxel_ysm::{controller::Animator, pack::Pack, roulette::ConfigButton};

    use super::*;

    /// Rejects the hub, transparent corners and empty pages while including both ring edges.
    #[test]
    fn sector_at_checks_the_annulus() {
        let inner = INNER_RATIO * WHEEL;
        let outer = OUTER_RATIO * WHEEL;
        for radius in [0., inner - 1., outer + 1.] {
            assert_eq!(
                RouletteWheel::sector_at(Vec2::new(0., -radius), 8, WHEEL),
                None
            );
        }
        for radius in [inner, outer] {
            assert_eq!(
                RouletteWheel::sector_at(Vec2::new(0., -radius), 8, WHEEL),
                Some(0)
            );
        }
        assert_eq!(
            RouletteWheel::sector_at(Vec2::splat(WHEEL / 2.), 8, WHEEL),
            None
        );
        assert_eq!(
            RouletteWheel::sector_at(Vec2::Y * LABEL_RADIUS, 0, WHEEL),
            None
        );
    }

    /// Numbers sectors clockwise and centers the first one across the angle wrap.
    #[test]
    fn sector_at_uses_the_page_count_and_clockwise_angles() {
        for (direction, sector) in
            [(-Vec2::Y, 0), (Vec2::X, 1), (Vec2::Y, 2), (-Vec2::X, 3)]
        {
            assert_eq!(
                RouletteWheel::sector_at(direction * LABEL_RADIUS, 4, WHEEL),
                Some(sector)
            );
            assert_eq!(
                RouletteWheel::sector_at(direction * LABEL_RADIUS, 1, WHEEL),
                Some(0)
            );
        }
        for (degrees, sector) in [(-23_f32, 7), (-22., 0), (22., 0), (23., 1)] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let point = Vec2::new(sin, -cos) * LABEL_RADIUS;
            assert_eq!(RouletteWheel::sector_at(point, 8, WHEEL), Some(sector));
        }
    }

    /// Moving over a wedge highlights it, and a primary click activates its label anchor.
    #[test]
    fn wheel_routes_pointer_events() {
        let mut app = App::new();
        app.init_resource::<Assets<RouletteWheelMaterial>>()
            .add_systems(Startup, |mut view: RouletteView<'_, '_>| {
                let body = view.commands.spawn_empty().id();
                let wheel = view.wheel(body, 4, false, None);
                view.commands.entity(wheel).insert((
                    ComputedNode { size: Vec2::splat(WHEEL), ..default() },
                    UiGlobalTransform::from_translation(Vec2::splat(WHEEL)),
                ));
                view.commands.spawn((RouletteControl::Slot(1), ChildOf(wheel)))
                    .observe(|event: On<'_, '_, Activate>, mut commands: Commands<'_, '_>| {
                        commands.entity(event.entity).insert(Name::new("Activated"));
                    });
            });
        app.update();
        let world = app.world_mut();
        let (wheel, material) = world
            .query::<(Entity, &MaterialNode<RouletteWheelMaterial>)>()
            .single(world)
            .map(|(wheel, material)| (wheel, material.0.clone()))
            .expect("one wheel");
        let pointer = Pointer::new(
            PointerId::Mouse,
            Location {
                target: NormalizedRenderTarget::None {
                    width: 840,
                    height: 840,
                },
                position: Vec2::splat(WHEEL) + Vec2::X * 180.,
            },
        );
        let hit = HitData::new(wheel, 0., None, None);
        world.trigger(PointerMove {
            entity: wheel,
            pointer: pointer.clone(),
            hit: hit.clone(),
            delta: Vec2::X,
        });
        let hover = |world: &World| {
            world
                .resource::<Assets<RouletteWheelMaterial>>()
                .get(&material)
                .expect("wheel material")
                .params
                .y
        };
        assert!((hover(world) - 1.).abs() < f32::EPSILON);
        world.trigger(PointerOut {
            entity: wheel,
            pointer: pointer.clone(),
            hit: hit.clone(),
        });
        assert!((hover(world) + 1.).abs() < f32::EPSILON);
        world.trigger(PointerClick {
            entity: wheel,
            pointer,
            hit,
            button: PointerButton::Primary,
            duration: std::time::Duration::ZERO,
            count: 1,
        });
        // Apply the queued activation and its observer's entity update.
        world.flush();
        assert!(
            world
                .query::<(&RouletteControl, &Name)>()
                .iter(world)
                .any(|(control, name)| *control == RouletteControl::Slot(1)
                    && name.as_str() == "Activated")
        );
    }

    /// Reordering slots and inserting new actions preserves their labels and click targets.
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
            .init_resource::<InventoryMenu>()
            .add_observer(RouletteScreen::activate)
            .add_systems(Update, RouletteScreen::rebuild);
        app.world_mut().spawn((
            LocalAvatar,
            AvatarRoot {
                animator: Animator::new(Arc::clone(&pack), 0),
                pack,
                bones: Vec::new(),
            },
        ));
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
