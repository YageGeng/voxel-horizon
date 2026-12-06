//! The settings screen: a glass panel of grouped preferences that apply as they change.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, SliderThumb, SliderValue, ValueChange};
use voxel_assets::{GameState, Translations};
use voxel_world::SaveWorld;

use super::controls::{Gauge, KNOB, SettingControl, THUMB, TRACK, ValueLabel};
use super::options::{Choice, OptionList, OptionLists};
use super::skin::Skin;
use super::{GameSettings, LocalizedText};
use crate::menu::CloseInventory;
use crate::theme::{EDGE, GlassScreen, TEXT, TEXT_DIM};

/// What a pressed entity may be: a control, a tier segment or a list entry.
type Pressable = (
    Option<&'static SettingControl>,
    Option<&'static Skin>,
    Option<&'static Choice>,
);

/// Parts that move with a value: slider thumbs, rail fills and the switch knob.
type Moving = Or<(With<SliderThumb>, With<Gauge>)>;

/// What the settings screen shows, read together for every value label.
#[derive(SystemParam)]
pub(super) struct SettingsView<'w> {
    settings: Res<'w, GameSettings>,
    translations: Res<'w, Translations>,
}

impl SettingsView<'_> {
    /// Whether any shown value may differ from the last sync.
    fn changed(&self) -> bool {
        self.settings.is_changed() || self.translations.is_changed()
    }

    /// Interface text in the current language, or the key without a content pack.
    fn text(&self, key: &'static str) -> String {
        self.translations
            .text(self.settings.locale(&self.translations), key)
            .to_owned()
    }

    /// Own name of `code`, or the code when the pack does not name it.
    fn language<'a>(&'a self, code: &'a str) -> &'a str {
        self.translations
            .languages()
            .find(|(c, _)| *c == code)
            .map_or(code, |(_, name)| name)
    }

    /// Text shown for `control`'s current value.
    fn value(&self, control: SettingControl) -> String {
        let settings = &*self.settings;
        match control {
            SettingControl::Fov => format!("{:.0}°", settings.fov),
            SettingControl::RenderDistance => format!(
                "{} {}",
                settings.render_distance,
                self.text("settings.render_distance.unit")
            ),
            SettingControl::FrameLimit if settings.max_fps == 0 => {
                self.text("settings.frame_limit.unlimited")
            }
            SettingControl::FrameLimit => settings.max_fps.to_string(),
            SettingControl::Language
                if self.translations.offers(&settings.language) =>
            {
                self.language(&settings.language).to_owned()
            }
            SettingControl::Language => format!(
                "{} ({})",
                self.text("settings.language.system"),
                self.language(settings.locale(&self.translations))
            ),
            SettingControl::Font if settings.font.is_empty() => {
                self.text("settings.font.system")
            }
            SettingControl::Font => settings.font.clone(),
            SettingControl::Vsync
            | SettingControl::Quality
            | SettingControl::Done
            | SettingControl::Leave => String::new(),
        }
    }
}

/// Root of the open settings screen.
#[derive(Component)]
pub(crate) struct SettingsPanel;

impl SettingsPanel {
    /// Builds the screen, with a button back to the title screen when `leave`;
    /// [`SettingsPanel::sync`] and [`Skin::paint`] fill in values and states.
    pub(crate) fn spawn(
        commands: &mut Commands<'_, '_>,
        leave: bool,
    ) -> Entity {
        let screen = GlassScreen::spawn(
            commands,
            "Settings screen",
            "settings.title",
            px(580),
        );
        commands.entity(screen.overlay).insert(Self);
        for (heading, controls) in SettingControl::SECTIONS {
            screen.heading(commands, heading);
            for &control in controls {
                Self::row(commands, screen.panel, control);
            }
        }
        commands.spawn((
            Node {
                height: px(1),
                margin: UiRect::vertical(px(6)),
                ..default()
            },
            BackgroundColor(EDGE),
            ChildOf(screen.panel),
        ));
        let footer = commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    ..default()
                },
                ChildOf(screen.panel),
                children![(
                    LocalizedText("settings.hint"),
                    TextFont::from_font_size(13.),
                    TextColor(TEXT_DIM),
                )],
            ))
            .id();
        let buttons = commands
            .spawn((
                Node {
                    column_gap: px(10),
                    ..default()
                },
                ChildOf(footer),
            ))
            .id();
        let leave = leave.then_some(SettingControl::Leave);
        for control in leave.iter().chain([&SettingControl::Done]) {
            let button = control.spawn(commands);
            commands.entity(buttons).add_child(button);
        }
        screen.overlay
    }

    /// Appends `control`'s row to `panel`: its name, its input, and a list for drop-downs.
    fn row(
        commands: &mut Commands<'_, '_>,
        panel: Entity,
        control: SettingControl,
    ) {
        let row = commands
            .spawn((
                Skin::Row,
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::axes(px(10), px(2)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
                ChildOf(panel),
                children![(
                    LocalizedText(control.key()),
                    TextFont::from_font_size(15.),
                    TextColor(TEXT),
                )],
            ))
            .id();
        let input = control.spawn(commands);
        commands.entity(row).add_child(input);
        if matches!(control, SettingControl::Language | SettingControl::Font) {
            OptionList::spawn(commands, row, control);
        }
    }

    /// Applies a press: a list entry, a graphics tier, the switch, a drop-down, or Done.
    pub(super) fn activate(
        event: On<'_, '_, Activate>,
        pressed: Query<'_, '_, Pressable>,
        mut settings: ResMut<'_, GameSettings>,
        translations: Res<'_, Translations>,
        mut lists: OptionLists<'_, '_>,
    ) {
        let Ok((control, skin, choice)) = pressed.get(event.entity) else {
            return;
        };
        if let Some(choice) = choice {
            let field = if choice.control == SettingControl::Language {
                &mut settings.language
            } else {
                &mut settings.font
            };
            field.clone_from(&choice.value);
            tracing::info!(
                "settings: {:?} set to {:?}",
                choice.control,
                choice.value
            );
            lists.close();
            return;
        }
        if let Some(&Skin::Segment(tier)) = skin {
            settings.graphics = tier;
            tracing::info!("settings: graphics {:?}", tier);
            lists.close();
            return;
        }
        let Some(&control) = control else {
            return;
        };
        match control {
            SettingControl::Vsync => {
                settings.vsync = !settings.vsync;
                tracing::info!("settings: vsync {}", settings.vsync);
                lists.close();
            }
            SettingControl::Language | SettingControl::Font => {
                lists.toggle(control, &settings, &translations);
            }
            SettingControl::Done => lists.commands.trigger(CloseInventory),
            // Everything is on disk before the exit systems take the world apart.
            SettingControl::Leave => {
                tracing::info!(
                    "settings: saving and returning to the title screen"
                );
                lists.commands.trigger(SaveWorld { wait: true });
                lists.commands.set_state(GameState::Title);
            }
            SettingControl::Fov
            | SettingControl::RenderDistance
            | SettingControl::FrameLimit
            | SettingControl::Quality => {}
        }
    }

    /// Stores a slider's new position in the settings.
    pub(super) fn slide(
        event: On<'_, '_, ValueChange<f32>>,
        controls: Query<'_, '_, &SettingControl>,
        mut settings: ResMut<'_, GameSettings>,
    ) {
        match controls.get(event.source) {
            Ok(SettingControl::Fov) => settings.fov = event.value,
            Ok(SettingControl::RenderDistance) => {
                settings.render_distance = event.value.round() as i32;
            }
            Ok(SettingControl::FrameLimit) => {
                settings.max_fps = SettingControl::frame_cap(event.value);
            }
            _ => return,
        }
        tracing::debug!(
            "settings: field of view {}, render distance {}, frame cap {}",
            settings.fov,
            settings.render_distance,
            settings.max_fps
        );
    }

    /// Shows current values: slider positions, rail fills, the switch knob and value labels.
    pub(super) fn sync(
        view: SettingsView<'_>,
        panels: Query<'_, '_, Ref<'_, Self>>,
        sliders: Query<'_, '_, (Entity, &SettingControl, &SliderValue)>,
        mut moving: Query<
            '_,
            '_,
            (&ChildOf, &mut Node, Option<&Gauge>),
            Moving,
        >,
        mut labels: Query<'_, '_, (&ValueLabel, &mut Text)>,
        mut commands: Commands<'_, '_>,
    ) {
        if !(view.changed() || panels.iter().any(|panel| panel.is_added())) {
            return;
        }
        let settings = &*view.settings;
        for (entity, control, value) in &sliders {
            let wanted = control.slider_value(settings);
            if (value.0 - wanted).abs() > f32::EPSILON {
                commands.entity(entity).insert(SliderValue(wanted));
            }
        }
        for (parent, mut node, gauge) in &mut moving {
            if gauge == Some(&Gauge::Knob) {
                node.left = px(if settings.vsync { KNOB.1 } else { KNOB.0 });
                continue;
            }
            let Ok((_, control, _)) = sliders.get(parent.parent()) else {
                continue;
            };
            let Some((start, end, _)) = control.range() else {
                continue;
            };
            let travel = (control.slider_value(settings) - start)
                / (end - start)
                * (TRACK - THUMB);
            // The fill reaches the thumb's center; the thumb itself moves along.
            if gauge.is_some() {
                node.width = px(travel + THUMB / 2.);
            } else {
                node.left = px(travel);
            }
        }
        for (label, mut text) in &mut labels {
            let shown = view.value(label.0);
            if text.0 != shown {
                text.0 = shown;
            }
        }
    }
}
