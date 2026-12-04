//! The inputs on the settings screen, each naming the preference it edits.

use bevy::prelude::*;
use bevy::ui_widgets::{
    Button as PressButton, Slider, SliderRange, SliderStep, SliderThumb,
    SliderValue, TrackClick,
};

use super::skin::Skin;
use super::{GameSettings, Graphics, LocalizedText};
use crate::theme::{ACCENT, EDGE, GLOW, RAIL, TEXT_BRIGHT};

/// Width of every control, so their left edges line up.
pub(super) const CONTROL: f32 = 300.;
/// Slider track width, leaving room for the value beside it.
pub(super) const TRACK: f32 = 210.;
/// Slider thumb width; the thumb travels the track minus its own width.
pub(super) const THUMB: f32 = 14.;
/// Switch knob offset when off and when on, inside the 42-pixel track.
pub(super) const KNOB: (f32, f32) = (2., 24.);

/// An input on the settings screen, naming the preference it edits.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
pub(super) enum SettingControl {
    Fov,
    RenderDistance,
    Vsync,
    FrameLimit,
    Quality,
    Language,
    Font,
    Done,
}

impl SettingControl {
    /// Sections in screen order: each heading's translation key and the controls under it.
    pub(super) const SECTIONS: [(&'static str, &'static [Self]); 2] = [
        (
            "settings.section.video",
            &[
                Self::Fov,
                Self::RenderDistance,
                Self::Quality,
                Self::Vsync,
                Self::FrameLimit,
            ],
        ),
        ("settings.section.interface", &[Self::Language, Self::Font]),
    ];

    /// Translation key of the row name, or of the button text for Done.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Fov => "settings.fov",
            Self::RenderDistance => "settings.render_distance",
            Self::Vsync => "settings.vsync",
            Self::FrameLimit => "settings.frame_limit",
            Self::Quality => "settings.quality",
            Self::Language => "settings.language",
            Self::Font => "settings.font",
            Self::Done => "settings.done",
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
            }
            Self::RenderDistance => {
                Some((*chunks.start() as f32, *chunks.end() as f32, 1.))
            }
            Self::FrameLimit => {
                Some((*fps.start() as f32, (*fps.end() + 10) as f32, 10.))
            }
            _ => None,
        }
    }

    /// Slider position for the current settings.
    pub(super) fn slider_value(self, settings: &GameSettings) -> f32 {
        match (self, self.range()) {
            (Self::Fov, _) => settings.fov,
            (Self::RenderDistance, _) => settings.render_distance as f32,
            (_, Some((_, unlimited, _))) if settings.max_fps == 0 => unlimited,
            _ => settings.max_fps as f32,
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

    /// Spawns the input for this preference: a slider, switch, segments, drop-down or button.
    pub(super) fn spawn(self, commands: &mut Commands<'_, '_>) -> Entity {
        let name = Name::new(format!("{self:?} setting"));
        match (self, self.range()) {
            (_, Some(range)) => self.slider(commands, name, range),
            (Self::Vsync, None) => self.switch(commands, name),
            (Self::Quality, None) => self.segments(commands, name),
            (Self::Done, None) => self.button(commands, name),
            (_, None) => self.select(commands, name),
        }
    }

    /// A rail lit up to a glowing thumb over `start..=end` in `step`s, with the value beside it.
    fn slider(
        self,
        commands: &mut Commands<'_, '_>,
        name: Name,
        (start, end, step): (f32, f32, f32),
    ) -> Entity {
        let rail = Node {
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(7),
            height: px(4),
            border_radius: BorderRadius::all(px(2)),
            ..default()
        };
        let slider = commands
            .spawn((
                Slider {
                    track_click: TrackClick::Snap,
                    ..default()
                },
                SliderRange::new(start, end),
                SliderStep(step),
                SliderValue(start),
                self,
                name,
                Node {
                    width: px(TRACK),
                    height: px(18),
                    flex_shrink: 0.,
                    ..default()
                },
                children![
                    (
                        Pickable::IGNORE,
                        Node {
                            right: px(0),
                            ..rail.clone()
                        },
                        BackgroundColor(RAIL),
                    ),
                    (
                        Gauge::Fill,
                        Pickable::IGNORE,
                        rail,
                        BackgroundColor(ACCENT),
                        BoxShadow::new(GLOW, px(0), px(0), px(0), px(6)),
                    ),
                    (
                        SliderThumb,
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            top: px(2),
                            width: px(THUMB),
                            height: px(THUMB),
                            border: UiRect::all(px(2)),
                            border_radius: BorderRadius::MAX,
                            ..default()
                        },
                        BackgroundColor(TEXT_BRIGHT),
                        BorderColor::all(ACCENT),
                        BoxShadow::new(GLOW, px(0), px(0), px(2), px(8)),
                    ),
                ],
            ))
            .id();
        let value = commands
            .spawn((
                ValueLabel(self),
                TextFont::from_font_size(14.),
                TextColor(ACCENT),
            ))
            .id();
        commands
            .spawn(Node {
                width: px(CONTROL),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .add_children(&[slider, value])
            .id()
    }

    /// A pill switch whose knob slides right and lights up when on.
    fn switch(self, commands: &mut Commands<'_, '_>, name: Name) -> Entity {
        let switch = commands
            .spawn((
                PressButton,
                self,
                name,
                Skin::Switch,
                Node {
                    width: px(44),
                    height: px(22),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                children![(
                    Gauge::Knob,
                    Pickable::IGNORE,
                    Node {
                        position_type: PositionType::Absolute,
                        top: px(2),
                        left: px(KNOB.0),
                        width: px(16),
                        height: px(16),
                        border_radius: BorderRadius::MAX,
                        ..default()
                    },
                    BackgroundColor(TEXT_BRIGHT),
                )],
            ))
            .id();
        // Left-aligned in the control column like the wider inputs.
        commands
            .spawn(Node {
                width: px(CONTROL),
                ..default()
            })
            .add_child(switch)
            .id()
    }

    /// One button per graphics tier, the chosen one filled and the tier automatic mode picked
    /// outlined.
    fn segments(self, commands: &mut Commands<'_, '_>, name: Name) -> Entity {
        let bar = commands
            .spawn((
                self,
                name,
                Node {
                    width: px(CONTROL),
                    height: px(28),
                    padding: UiRect::all(px(2)),
                    column_gap: px(2),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
                BorderColor::all(EDGE),
            ))
            .id();
        for tier in [Graphics::Auto, Graphics::Performance, Graphics::High] {
            commands.spawn((
                PressButton,
                Skin::Segment(tier),
                Name::new(format!("{tier:?} quality")),
                Node {
                    flex_grow: 1.,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(3)),
                    ..default()
                },
                ChildOf(bar),
                children![(
                    LocalizedText(tier.key()),
                    TextFont::from_font_size(14.),
                    TextColor(TEXT_BRIGHT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                )],
            ));
        }
        bar
    }

    /// An outlined box showing the current choice, with a caret for its list.
    fn select(self, commands: &mut Commands<'_, '_>, name: Name) -> Entity {
        commands
            .spawn((
                PressButton,
                self,
                name,
                Skin::Field,
                Node {
                    width: px(CONTROL),
                    height: px(28),
                    padding: UiRect::horizontal(px(10)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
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
                        BorderColor::all(ACCENT),
                        UiTransform::from_rotation(Rot2::degrees(45.)),
                        Pickable::IGNORE,
                    ),
                ],
            ))
            .id()
    }

    /// The glowing main action.
    fn button(self, commands: &mut Commands<'_, '_>, name: Name) -> Entity {
        commands
            .spawn((
                PressButton,
                self,
                name,
                Skin::Primary,
                Node {
                    width: px(132),
                    height: px(30),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
                BoxShadow::new(GLOW, px(0), px(0), px(0), px(12)),
                children![(
                    LocalizedText(self.key()),
                    TextFont::from_font_size(15.),
                    TextColor(TEXT_BRIGHT),
                    Pickable::IGNORE,
                )],
            ))
            .id()
    }
}

/// Text showing the current value of a control.
#[derive(Component)]
#[require(Text)]
pub(super) struct ValueLabel(pub(super) SettingControl);

/// A part that moves with its control's value.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
pub(super) enum Gauge {
    /// The lit part of a slider's rail, up to the thumb.
    Fill,
    /// The vertical sync switch's knob.
    Knob,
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
