//! How each surface of the settings and title screens answers the pointer, and the widgets
//! built from those surfaces: buttons, boxes, sliders and switches.

use std::ops::RangeInclusive;

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::{
    Button as PressButton, Slider, SliderRange, SliderStep, SliderThumb,
    SliderValue, TrackClick,
};

use super::LocalizedText;
use crate::theme::{
    ACCENT, ACCENT_FILL, ACCENT_HOVER, EDGE, FIELD, FIELD_HOVER, GLOW, RAIL,
    ROW_HOVER, TEXT_BRIGHT,
};

/// Width of every control, so their left edges line up.
pub(super) const CONTROL: f32 = 300.;
/// Slider track width, leaving room for the value beside it.
pub(super) const TRACK: f32 = 210.;
/// Slider thumb width; the thumb travels the track minus its own width.
pub(super) const THUMB: f32 = 14.;
/// Switch knob offset when off and when on, inside the 42-pixel track.
pub(super) const KNOB: (f32, f32) = (2., 24.);

/// A surface of a menu screen that lights up under the pointer or when chosen.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
#[require(Hovered, BackgroundColor, BorderColor)]
pub(crate) enum Skin {
    /// One preference's row.
    Row,
    /// An outlined box such as a drop-down.
    Field,
    /// A switch's track, lit while on; its panel keeps the state current.
    Switch(bool),
    /// The screen's main action.
    Primary,
    /// One entry of an open list.
    Choice,
    /// One entry of a list with a lasting choice, such as a saved world; `true` when chosen.
    Entry(bool),
}

impl Skin {
    /// Face and outline for this surface, given the pointer.
    fn colors(self, hovered: bool) -> (Color, Color) {
        let lit = |on: Color, off: Color| if hovered { on } else { off };
        match self {
            Self::Row => (lit(ROW_HOVER, Color::NONE), Color::NONE),
            Self::Field => (lit(FIELD_HOVER, FIELD), lit(ACCENT, EDGE)),
            Self::Choice => (lit(FIELD_HOVER, Color::NONE), Color::NONE),
            Self::Switch(true) => (lit(ACCENT_HOVER, ACCENT_FILL), ACCENT),
            Self::Switch(false) => (lit(FIELD_HOVER, FIELD), lit(ACCENT, EDGE)),
            Self::Primary => (lit(ACCENT_HOVER, ACCENT_FILL), ACCENT),
            Self::Entry(true) => (FIELD_HOVER, ACCENT),
            Self::Entry(false) => (lit(ROW_HOVER, Color::NONE), Color::NONE),
        }
    }

    /// Spawns a screen's main action, labelled with the translation of `key`; presses
    /// arrive as `Activate`.
    pub(crate) fn button<'a>(
        commands: &'a mut Commands<'_, '_>,
        key: &'static str,
    ) -> EntityCommands<'a> {
        commands.spawn((
            PressButton,
            Self::Primary,
            Node {
                min_width: px(132),
                height: px(30),
                // A full row of buttons overflows rather than wrapping a label.
                flex_shrink: 0.,
                padding: UiRect::horizontal(px(16)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BoxShadow::new(GLOW, px(0), px(0), px(0), px(12)),
            children![(
                LocalizedText(key),
                TextFont::from_font_size(15.),
                TextColor(TEXT_BRIGHT),
                Pickable::IGNORE,
            )],
        ))
    }

    /// Repaints surfaces whose pointer state or shown state changed; idle frames write nothing.
    pub(super) fn paint(
        mut surfaces: Query<
            '_,
            '_,
            (
                Ref<'_, Self>,
                Ref<'_, Hovered>,
                &mut BackgroundColor,
                &mut BorderColor,
            ),
        >,
    ) {
        for (skin, hovered, mut face, mut edge) in &mut surfaces {
            if skin.is_changed() || hovered.is_changed() {
                let (fill, line) = skin.colors(hovered.0);
                face.set_if_neq(BackgroundColor(fill));
                edge.set_if_neq(BorderColor::all(line));
            }
        }
    }

    /// A rail lit up to a glowing thumb over `start..=end` in `step`s, with the value beside it.
    /// `input` marks the slider for its panel and `value` the label showing its value.
    pub(super) fn slider(
        commands: &mut Commands<'_, '_>,
        input: impl Bundle,
        value: impl Bundle,
        range: RangeInclusive<f32>,
        step: f32,
    ) -> Entity {
        let (start, end) = range.into_inner();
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
                input,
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
            .spawn((value, TextFont::from_font_size(14.), TextColor(ACCENT)))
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

    /// A pill switch whose knob slides right and lights up when on; `input` marks it for its
    /// panel, which keeps its [`Skin::Switch`] state current.
    pub(super) fn switch(
        commands: &mut Commands<'_, '_>,
        input: impl Bundle,
    ) -> Entity {
        let switch = commands
            .spawn((
                PressButton,
                input,
                Skin::Switch(false),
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

    /// The outlined box every boxed input shares.
    pub(super) fn field() -> Node {
        Node {
            width: px(CONTROL),
            height: px(28),
            padding: UiRect::horizontal(px(10)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(4)),
            ..default()
        }
    }

    /// An outlined box showing the current choice. It is not a `Button`, which would also
    /// activate on a right click; clicks arrive as `PointerClick` and carry their button.
    /// `input` marks the box for its panel and `value` the label showing the choice.
    pub(super) fn cycle(
        commands: &mut Commands<'_, '_>,
        input: impl Bundle,
        value: impl Bundle,
    ) -> Entity {
        commands
            .spawn((
                input,
                Skin::Field,
                Self::field(),
                children![(
                    value,
                    TextFont::from_font_size(14.),
                    TextColor(TEXT_BRIGHT),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                )],
            ))
            .id()
    }
}

/// A part that moves with its control's value.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
pub(super) enum Gauge {
    /// The lit part of a slider's rail, up to the thumb.
    Fill,
    /// A switch's knob, placed by the switch's [`Skin::Switch`] state.
    Knob,
}

/// Parts that move with a slider's value: its thumb and its lit rail.
type SliderParts = Or<(With<SliderThumb>, With<Gauge>)>;

impl Gauge {
    /// Moves every slider's thumb to its value and lights its rail up to the thumb's center,
    /// on any screen.
    pub(super) fn place_sliders(
        sliders: Query<'_, '_, (&SliderValue, &SliderRange)>,
        mut parts: Query<
            '_,
            '_,
            (&ChildOf, &mut Node, Option<&Self>),
            SliderParts,
        >,
    ) {
        for (parent, mut node, gauge) in &mut parts {
            if gauge == Some(&Self::Knob) {
                continue;
            }
            let Ok((value, range)) = sliders.get(parent.parent()) else {
                continue;
            };
            let span = (range.end() - range.start()).max(f32::EPSILON);
            let travel = (value.0 - range.start()) / span * (TRACK - THUMB);
            if gauge.is_some() {
                let width = px(travel + THUMB / 2.);
                if node.width != width {
                    node.width = width;
                }
            } else if node.left != px(travel) {
                node.left = px(travel);
            }
        }
    }

    /// Slides each switch's knob to the side its [`Skin::Switch`] state shows, on any screen.
    pub(super) fn place_knobs(
        switches: Query<'_, '_, Ref<'_, Skin>>,
        mut knobs: Query<'_, '_, (&ChildOf, &Self, &mut Node)>,
    ) {
        for (parent, gauge, mut node) in &mut knobs {
            if *gauge != Self::Knob {
                continue;
            }
            let Ok(skin) = switches.get(parent.parent()) else {
                continue;
            };
            let left = px(if *skin == Skin::Switch(true) {
                KNOB.1
            } else {
                KNOB.0
            });
            if node.left != left {
                node.left = left;
            }
        }
    }
}
