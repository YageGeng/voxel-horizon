//! The inputs on the settings screen, each naming the preference it edits.

use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui_widgets::Button as PressButton;

use super::skin::Skin;
use super::{GameSettings, LocalizedText};
use crate::theme::{TEXT_BRIGHT, TEXT_DIM};

/// An input on the settings screen, naming the preference it edits.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
pub(super) enum SettingControl {
    Fov,
    RenderDistance,
    Vsync,
    FrameLimit,
    /// Switches shaders on or off; off renders like the classic game.
    Shaders,
    /// The shader preset, stepped forward by a left click and back by a right click.
    ShaderPreset,
    /// Opens the shader settings screen.
    ShaderScreen,
    Language,
    Font,
    /// Audio has its own page to leave room for hosting controls on short screens.
    AudioScreen,
    MasterVolume,
    AmbientVolume,
    EffectsVolume,
    MusicVolume,
    MuteAll,
    AudioBack,
    /// Opens the player model screen.
    AvatarScreen,
    Done,
    /// Saves the world and returns to the title screen.
    Leave,
}

impl SettingControl {
    /// Sections in screen order: each heading's translation key and the controls under it.
    pub(super) const SECTIONS: [(&'static str, &'static [Self]); 2] = [
        (
            "settings.section.video",
            &[
                Self::Fov,
                Self::RenderDistance,
                Self::Shaders,
                Self::ShaderPreset,
                Self::ShaderScreen,
                Self::Vsync,
                Self::FrameLimit,
            ],
        ),
        (
            "settings.section.interface",
            &[
                Self::Language,
                Self::Font,
                Self::AudioScreen,
                Self::AvatarScreen,
            ],
        ),
    ];

    /// Translation key of the row name, or of the button text for Done and Leave.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Fov => "settings.fov",
            Self::RenderDistance => "settings.render_distance",
            Self::Vsync => "settings.vsync",
            Self::FrameLimit => "settings.frame_limit",
            Self::Shaders => "settings.shader.enabled",
            Self::ShaderPreset => "settings.shader",
            Self::ShaderScreen => "settings.shader.screen",
            Self::Language => "settings.language",
            Self::Font => "settings.font",
            Self::AudioScreen => "settings.audio.screen",
            Self::MasterVolume => "settings.audio.master",
            Self::AmbientVolume => "settings.audio.ambient",
            Self::EffectsVolume => "settings.audio.effects",
            Self::MusicVolume => "settings.audio.music",
            Self::MuteAll => "settings.audio.muted",
            Self::AudioBack => "settings.audio.back",
            Self::AvatarScreen => "settings.avatar",
            Self::Done => "settings.done",
            Self::Leave => "settings.leave",
        }
    }

    /// Start, end and step of the numeric preferences; the frame cap's last step is
    /// "unlimited".
    pub(super) fn range(self) -> Option<(f32, f32, f32)> {
        let fps = &GameSettings::MAX_FPS;
        let chunks = &GameSettings::RENDER_DISTANCE;
        match self {
            Self::Fov => {
                Some((*GameSettings::FOV.start(), *GameSettings::FOV.end(), 1.))
            },
            Self::RenderDistance => {
                Some((*chunks.start() as f32, *chunks.end() as f32, 1.))
            },
            Self::FrameLimit => {
                Some((*fps.start() as f32, (*fps.end() + 10) as f32, 10.))
            },
            // The UI uses integer percentages; the saved mix keeps linear gain.
            Self::MasterVolume
            | Self::AmbientVolume
            | Self::EffectsVolume
            | Self::MusicVolume => Some((0., 100., 1.)),
            _ => None,
        }
    }

    /// Slider position for the current settings.
    pub(super) fn slider_value(self, settings: &GameSettings) -> f32 {
        match (self, self.range()) {
            (Self::Fov, _) => settings.fov,
            (Self::RenderDistance, _) => settings.render_distance as f32,
            // Only the frame cap has a sentinel. It must never move a volume slider.
            (Self::FrameLimit, Some((_, unlimited, _)))
                if settings.max_fps == 0 =>
            {
                unlimited
            },
            (Self::FrameLimit, _) => settings.max_fps as f32,
            (Self::MasterVolume, _) => (settings.audio.master * 100.).round(),
            (Self::AmbientVolume, _) => (settings.audio.ambient * 100.).round(),
            (Self::EffectsVolume, _) => (settings.audio.effects * 100.).round(),
            (Self::MusicVolume, _) => (settings.audio.music * 100.).round(),
            _ => 0.,
        }
    }

    /// The value a drop-down holds: the language or font, empty when it follows the system.
    pub(super) fn chosen(self, settings: &GameSettings) -> &str {
        if self == Self::Language {
            &settings.language
        } else {
            &settings.font
        }
    }

    /// Frame cap for a frame-limit slider position; the last step means unlimited.
    pub(super) fn frame_cap(value: f32) -> u32 {
        u32::try_from(value.round() as i64)
            .ok()
            .filter(|cap| GameSettings::MAX_FPS.contains(cap))
            .unwrap_or(0)
    }

    /// Spawns the input for this preference: a slider, switch, cycle box, drop-down or button.
    pub(super) fn spawn(self, commands: &mut Commands<'_, '_>) -> Entity {
        let name = Name::new(format!("{self:?} setting"));
        match (self, self.range()) {
            (_, Some((start, end, step))) => Skin::slider(
                commands,
                (self, name),
                ValueLabel(self),
                start..=end,
                step,
            ),
            (Self::Vsync | Self::Shaders | Self::MuteAll, None) => {
                Skin::switch(commands, (self, name))
            },
            (Self::ShaderPreset, None) => {
                Skin::cycle(commands, (self, name), ValueLabel(self))
            },
            (
                Self::ShaderScreen | Self::AvatarScreen | Self::AudioScreen,
                None,
            ) => self.open(commands, name),
            (Self::Done | Self::AudioBack, None) => {
                Skin::button(commands, self.key()).insert((self, name)).id()
            },
            (Self::Leave, None) => {
                Skin::button_with(commands, Skin::Ghost, self.key())
                    .insert((self, name))
                    .id()
            },
            (_, None) => self.select(commands, name),
        }
    }

    /// An outlined button opening another screen, labelled with this control's action.
    fn open(self, commands: &mut Commands<'_, '_>, name: Name) -> Entity {
        commands
            .spawn((
                PressButton,
                self,
                name,
                Skin::Field,
                Skin::field(),
                children![(
                    LocalizedText(match self {
                        Self::AvatarScreen => "settings.avatar.open",
                        Self::AudioScreen => "settings.audio.open",
                        _ => "settings.shader.open",
                    }),
                    TextFont::from_font_size(14.),
                    TextColor(TEXT_BRIGHT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                )],
            ))
            .id()
    }

    /// An outlined box showing the current choice, with a caret for its list.
    fn select(self, commands: &mut Commands<'_, '_>, name: Name) -> Entity {
        commands
            .spawn((
                PressButton,
                self,
                name,
                Skin::Field,
                Skin::field(),
                children![
                    (
                        ValueLabel(self),
                        TextFont::from_font_size(14.),
                        TextColor(TEXT_BRIGHT),
                        TextLayout::no_wrap(),
                        Pickable::IGNORE,
                    ),
                    // A drawn chevron, not a "▾" glyph: system UI fonts lack it, and the
                    // first search for a fallback font stalled the first opening for ~50 ms.
                    (
                        Node {
                            width: px(6),
                            height: px(6),
                            margin: UiRect::bottom(px(3)),
                            border: UiRect {
                                right: px(1.5),
                                bottom: px(1.5),
                                ..default()
                            },
                            ..default()
                        },
                        BorderColor::all(TEXT_DIM),
                        UiTransform::from_rotation(Rot2::degrees(45.)),
                        Pickable::IGNORE,
                    ),
                ],
            ))
            .id()
    }
}

/// Text showing the current value of a control.
#[derive(Component)]
#[require(Text)]
pub(super) struct ValueLabel(pub(super) SettingControl);

/// Which way a click steps a cycle box, which reads its button from the click itself.
pub trait CycleClick {
    /// Forward on the primary button, back on the secondary, not at all on the middle one.
    fn cycle_forward(self) -> Option<bool>;
}

impl CycleClick for PointerButton {
    /// Maps primary and secondary clicks to opposite steps.
    fn cycle_forward(self) -> Option<bool> {
        match self {
            Self::Primary => Some(true),
            Self::Secondary => Some(false),
            Self::Middle => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frame-limit slider's last step is unlimited, and every other step is a cap.
    #[test]
    fn frame_limit_slider_maps_its_last_step_to_unlimited() {
        assert_eq!(SettingControl::frame_cap(30.), 30);
        assert_eq!(SettingControl::frame_cap(250.), 250);
        assert_eq!(SettingControl::frame_cap(260.), 0);
        let unlimited = GameSettings::default();
        assert_eq!(
            SettingControl::FrameLimit
                .slider_value(&unlimited)
                .to_bits(),
            260f32.to_bits()
        );
    }
}
