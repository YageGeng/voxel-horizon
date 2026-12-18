//! A translucent mist-grey settings panel with grouped preferences that apply as they change.

use bevy::ecs::system::SystemParam;
use bevy::picking::events::PointerClick;
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, SliderValue, ValueChange};
use voxel_assets::Translations;
use voxel_core::GameState;
use voxel_render::{AutoProfile, ShaderProfile};
use voxel_world::SaveWorld;

use super::controls::{CycleClick, SettingControl, ValueLabel};
use super::options::{Choice, OptionList, OptionLists};
use super::skin::Skin;
use super::{GameSettings, LocalizedText, ShaderPreset};
use crate::theme::{DIVIDER, GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM};
use crate::{CloseScreen, OpenAvatarScreen, SettingsPage};

/// What a pressed entity may be: a control or a list entry.
type Pressable = (Option<&'static SettingControl>, Option<&'static Choice>);

/// What the settings screen shows, read together for every value label.
#[derive(SystemParam)]
pub(super) struct SettingsView<'w> {
    settings: Res<'w, GameSettings>,
    translations: Res<'w, Translations>,
    auto: Res<'w, AutoProfile>,
}

impl SettingsView<'_> {
    /// Whether any shown value may differ from the last sync.
    pub(super) fn changed(&self) -> bool {
        self.settings.is_changed()
            || self.translations.is_changed()
            || self.auto.is_changed()
    }

    /// The preset automatic resolves to.
    pub(super) fn auto(&self) -> ShaderProfile {
        self.auto.0
    }

    /// Name of the shader preset: custom once edited, and automatic with the preset it
    /// resolved to, since the player cannot otherwise see what automatic chose.
    fn preset(&self) -> String {
        let shaders = &self.settings.shaders;
        match shaders.preset {
            _ if shaders.custom => self.text("settings.shader.preset.custom"),
            ShaderPreset::Auto => format!(
                "{} ({})",
                self.text(ShaderPreset::Auto.key()),
                self.text(ShaderPreset::from(self.auto()).key())
            ),
            preset => self.text(preset.key()),
        }
    }

    /// The preferences shown.
    pub(super) fn settings(&self) -> &GameSettings {
        &self.settings
    }

    /// Interface text in the current language, or the key without a content pack.
    pub(super) fn text(&self, key: &'static str) -> String {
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
    pub(super) fn value(&self, control: SettingControl) -> String {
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
            },
            SettingControl::FrameLimit => settings.max_fps.to_string(),
            // Show the same rounded percentage as the thumb without quantizing the file.
            SettingControl::MasterVolume
            | SettingControl::AmbientVolume
            | SettingControl::EffectsVolume
            | SettingControl::MusicVolume => {
                format!("{:.0}%", control.slider_value(settings))
            },
            SettingControl::Language
                if self.translations.offers(&settings.language) =>
            {
                self.language(&settings.language).to_owned()
            },
            SettingControl::Language => format!(
                "{} ({})",
                self.text("settings.language.system"),
                self.language(settings.locale(&self.translations))
            ),
            SettingControl::Font if settings.font.is_empty() => {
                self.text("settings.font.system")
            },
            SettingControl::Font => settings.font.clone(),
            SettingControl::ShaderPreset => self.preset(),
            SettingControl::Vsync
            | SettingControl::Shaders
            | SettingControl::ShaderScreen
            | SettingControl::AudioScreen
            | SettingControl::AudioBack
            | SettingControl::MuteAll
            | SettingControl::AvatarScreen
            | SettingControl::Done
            | SettingControl::Leave => String::new(),
        }
    }
}

/// Live status of the integrated server shown below the settings buttons.
#[derive(Component)]
pub(super) struct LanLabel;

impl SettingsPanel {
    /// Requests an ephemeral LAN listener for this session.
    fn open_lan(_: On<'_, '_, Activate>, mut commands: Commands<'_, '_>) {
        commands.trigger(crate::OpenToLanRequest);
    }

    /// Refreshes the published port after the simulation thread has bound its socket.
    pub(super) fn lan_status(
        status: Res<'_, crate::LanHostStatus>,
        view: SettingsView<'_>,
        mut labels: Query<'_, '_, &mut Text, With<LanLabel>>,
    ) {
        for mut text in &mut labels {
            let value = status
                .addr
                .map(|addr| {
                    view.text("settings.lan_port")
                        .replace("%s", &addr.port().to_string())
                })
                .or_else(|| status.error.clone())
                .unwrap_or_default();
            text.set_if_neq(Text::new(value));
        }
    }
}

/// Root of the open settings screen.
#[derive(Component)]
pub struct SettingsPanel;

impl SettingsPanel {
    /// Builds the screen, with a button back to the title screen when `leave`;
    /// `SettingsPanel::sync` and `Skin::paint` fill in values and states.
    pub fn spawn(commands: &mut Commands<'_, '_>, leave: bool) -> Entity {
        let screen = GlassScreen::spawn(
            commands,
            "Settings screen",
            "settings.title",
            px(620),
        );
        commands.entity(screen.overlay).insert(Self);
        for (heading, controls) in SettingControl::SECTIONS {
            screen.heading(commands, heading);
            let section = commands
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(2),
                        ..default()
                    },
                    ChildOf(screen.panel),
                ))
                .id();
            for &control in controls {
                Self::row(commands, section, control);
            }
        }
        commands.spawn((
            Node {
                height: px(1),
                margin: UiRect::new(px(0), px(0), px(8), px(8)),
                ..default()
            },
            BackgroundColor(DIVIDER),
            ChildOf(screen.panel),
        ));
        let footer = commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    // Leave room for the hint to wrap beside longer translated actions.
                    column_gap: px(10),
                    ..default()
                },
                ChildOf(screen.panel),
                children![(
                    LocalizedText("settings.hint"),
                    Node {
                        // Allocate all space left by the actions, not just the longest word.
                        flex_basis: px(0),
                        flex_grow: 1.,
                        min_width: px(0),
                        ..default()
                    },
                    TextFont::from_font_size(13.),
                    TextColor(TEXT_DIM),
                )],
            ))
            .id();
        let buttons = commands
            .spawn((
                Node {
                    // An integrated host also has Open to LAN. Keep Done inside the panel.
                    flex_shrink: 0.,
                    column_gap: px(10),
                    ..default()
                },
                ChildOf(footer),
            ))
            .id();
        // Resolve hosting availability here so panel callers need no transport context.
        commands.queue(move |world: &mut World| {
            if world.contains_resource::<crate::LanHostStatus>() {
                let mut commands = world.commands();
                Skin::button_with(
                    &mut commands,
                    Skin::Secondary,
                    "settings.open_lan",
                )
                .insert(ChildOf(buttons))
                .observe(Self::open_lan);
                commands.spawn((
                    LanLabel,
                    Text::default(),
                    ChildOf(screen.panel),
                ));
            }
        });
        let leave = leave.then_some(SettingControl::Leave);
        for control in leave.iter().chain([&SettingControl::Done]) {
            let button = control.spawn(commands);
            commands.entity(buttons).add_child(button);
        }
        screen.overlay
    }

    /// Builds the audio subpage using the same columns and skins as the main settings.
    pub fn audio(commands: &mut Commands<'_, '_>) -> Entity {
        let screen = GlassScreen::spawn(
            commands,
            "Audio settings screen",
            "settings.audio.screen",
            px(620),
        );
        // Space adjacent tracks apart so their thumbs stay easy to target on a short screen.
        let rows = commands
            .spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(8),
                    ..default()
                },
                ChildOf(screen.panel),
            ))
            .id();
        for control in [
            SettingControl::MasterVolume,
            SettingControl::AmbientVolume,
            SettingControl::EffectsVolume,
            SettingControl::MusicVolume,
            SettingControl::MuteAll,
        ] {
            Self::row(commands, rows, control);
        }
        let back = SettingControl::AudioBack.spawn(commands);
        commands
            .spawn((
                Node {
                    justify_content: JustifyContent::FlexEnd,
                    border: UiRect::top(px(1)),
                    margin: UiRect::top(px(8)),
                    padding: UiRect::top(px(12)),
                    ..default()
                },
                BorderColor::all(DIVIDER),
                ChildOf(screen.panel),
            ))
            .add_child(back);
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
                    padding: UiRect::axes(px(12), px(3)),
                    border_radius: BorderRadius::all(px(6)),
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

    /// Applies a press: a list entry, the switch, a drop-down, or Done.
    pub(super) fn activate(
        event: On<'_, '_, Activate>,
        pressed: Query<'_, '_, Pressable>,
        mut settings: ResMut<'_, GameSettings>,
        translations: Res<'_, Translations>,
        mut lists: OptionLists<'_, '_>,
    ) {
        let Ok((control, choice)) = pressed.get(event.entity) else {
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
        let Some(&control) = control else {
            return;
        };
        match control {
            // Muting changes only the effective master, leaving all four sliders editable.
            SettingControl::MuteAll => {
                settings.audio.muted = !settings.audio.muted
            },
            SettingControl::AudioScreen => {
                lists.commands.trigger(SettingsPage::Audio)
            },
            SettingControl::AudioBack => {
                lists.commands.trigger(SettingsPage::Main)
            },
            SettingControl::Vsync => {
                settings.vsync = !settings.vsync;
                tracing::info!("settings: vsync {}", settings.vsync);
                lists.close();
            },
            SettingControl::Shaders => {
                settings.shaders.enabled = !settings.shaders.enabled;
                tracing::info!(
                    "settings: shaders {}",
                    settings.shaders.enabled
                );
                lists.close();
            },
            SettingControl::Language | SettingControl::Font => {
                lists.toggle(control, &settings, &translations);
            },
            SettingControl::Done => lists.commands.trigger(CloseScreen),
            // A local world saves here. Integrated hosts acknowledge on session close
            // and can retain their paused server behind the title's recovery dialog.
            SettingControl::Leave => {
                tracing::info!(
                    "settings: saving and returning to the title screen"
                );
                lists.commands.trigger(SaveWorld { wait: true });
                lists.commands.trigger(CloseScreen);
                lists.commands.set_state(GameState::Title);
            },
            SettingControl::Fov
            | SettingControl::MasterVolume
            | SettingControl::AmbientVolume
            | SettingControl::EffectsVolume
            | SettingControl::MusicVolume
            | SettingControl::RenderDistance
            | SettingControl::FrameLimit
            | SettingControl::ShaderPreset => {},
            SettingControl::ShaderScreen => {
                lists.commands.trigger(SettingsPage::Shaders);
            },
            SettingControl::AvatarScreen => {
                lists.commands.trigger(OpenAvatarScreen);
            },
        }
    }

    /// Steps the shader preset forward on a left click and back on a right click.
    pub(super) fn click(
        event: On<'_, '_, PointerClick>,
        controls: Query<'_, '_, &SettingControl>,
        mut settings: ResMut<'_, GameSettings>,
        auto: Res<'_, AutoProfile>,
    ) {
        // Presets stay as they are while shaders are off.
        if controls.get(event.entity) != Ok(&SettingControl::ShaderPreset)
            || !settings.shaders.enabled
        {
            return;
        }
        let Some(forward) = event.button.cycle_forward() else {
            return;
        };
        settings.shaders.cycle(auto.0, forward);
        tracing::info!("settings: shader preset {:?}", settings.shaders.preset);
    }

    /// Stores a slider's new position in the settings.
    pub(super) fn slide(
        event: On<'_, '_, ValueChange<f32>>,
        controls: Query<'_, '_, &SettingControl>,
        mut settings: ResMut<'_, GameSettings>,
    ) {
        let Ok(&control) = controls.get(event.source) else {
            return;
        };
        // A non-finite input cannot be represented by a slider or a saved gain.
        if !event.value.is_finite() {
            return;
        }
        // Only the selected field participates in change detection. Repeated
        // events within a step must not restart the save timer or log every drag.
        let mut level = match control {
            SettingControl::MasterVolume => {
                settings.map_unchanged(|s| &mut s.audio.master)
            },
            SettingControl::AmbientVolume => {
                settings.map_unchanged(|s| &mut s.audio.ambient)
            },
            SettingControl::EffectsVolume => {
                settings.map_unchanged(|s| &mut s.audio.effects)
            },
            SettingControl::MusicVolume => {
                settings.map_unchanged(|s| &mut s.audio.music)
            },
            SettingControl::Fov => {
                settings.fov = event.value;
                return;
            },
            SettingControl::RenderDistance => {
                settings.render_distance = event.value.round() as i32;
                return;
            },
            SettingControl::FrameLimit => {
                settings.max_fps = SettingControl::frame_cap(event.value);
                return;
            },
            _ => return,
        };
        level.set_if_neq(event.value.round().clamp(0., 100.) / 100.);
    }

    /// Shows current values on the sliders and switches, on whichever screen they appear:
    /// the shader screen shares the shaders switch.
    pub(super) fn sync(
        view: SettingsView<'_>,
        added: Query<'_, '_, (), Added<SettingControl>>,
        sliders: Query<'_, '_, (Entity, &SettingControl, &SliderValue)>,
        mut switches: Query<'_, '_, (&SettingControl, &mut Skin)>,
        mut commands: Commands<'_, '_>,
    ) {
        if !view.changed() && added.is_empty() {
            return;
        }
        let settings = &*view.settings;
        for (entity, control, value) in &sliders {
            let wanted = control.slider_value(settings);
            if (value.0 - wanted).abs() > f32::EPSILON {
                commands.entity(entity).insert(SliderValue(wanted));
            }
        }
        for (control, mut skin) in &mut switches {
            match control {
                SettingControl::MuteAll => {
                    skin.set_if_neq(Skin::Switch(settings.audio.muted));
                },
                SettingControl::Vsync => {
                    skin.set_if_neq(Skin::Switch(settings.vsync));
                },
                SettingControl::Shaders => {
                    skin.set_if_neq(Skin::Switch(settings.shaders.enabled));
                },
                _ => {},
            }
        }
    }

    /// Shows each value label's current value, on any settings screen.
    pub(super) fn refresh_labels(
        view: SettingsView<'_>,
        mut labels: Query<
            '_,
            '_,
            (Ref<'_, ValueLabel>, &mut Text, &mut TextColor),
        >,
    ) {
        for (label, mut text, mut color) in &mut labels {
            if view.changed() || label.is_added() {
                text.set_if_neq(Text(view.value(label.0)));
                // The preset rests while shaders are off.
                if label.0 == SettingControl::ShaderPreset {
                    color.set_if_neq(TextColor(
                        if view.settings.shaders.enabled {
                            TEXT_BRIGHT
                        } else {
                            TEXT_DIM
                        },
                    ));
                }
            }
        }
    }
}
