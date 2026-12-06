//! How each surface of the settings and title screens answers the pointer and the
//! preferences it shows.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Button as PressButton;

use voxel_render::TerrainQuality;

use super::{GameSettings, Graphics, LocalizedText};
use crate::theme::{
    ACCENT, ACCENT_FILL, ACCENT_HOVER, ACCENT_SOFT, EDGE, FIELD, FIELD_HOVER,
    GLOW, ROW_HOVER, TEXT_BRIGHT,
};

/// A surface of a menu screen that lights up under the pointer or when chosen.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
#[require(Hovered, BackgroundColor, BorderColor)]
pub(crate) enum Skin {
    /// One preference's row.
    Row,
    /// An outlined box such as a drop-down.
    Field,
    /// The choice of one graphics tier.
    Segment(Graphics),
    /// The vertical sync switch's track.
    Switch,
    /// The screen's main action.
    Primary,
    /// One entry of an open list.
    Choice,
    /// One entry of a list with a lasting choice, such as a saved world; `true` when chosen.
    Entry(bool),
}

impl Skin {
    /// Face and outline for this surface, given the pointer, the preferences it shows and
    /// the tier automatic mode `picked`.
    fn colors(
        self,
        hovered: bool,
        settings: &GameSettings,
        picked: Option<Graphics>,
    ) -> (Color, Color) {
        let lit = |on: Color, off: Color| if hovered { on } else { off };
        match self {
            Self::Row => (lit(ROW_HOVER, Color::NONE), Color::NONE),
            Self::Field => (lit(FIELD_HOVER, FIELD), lit(ACCENT, EDGE)),
            Self::Segment(tier) if settings.graphics == tier => {
                (ACCENT_FILL, ACCENT)
            }
            // Automatic mode outlines the tier it runs at instead of naming it.
            Self::Segment(tier)
                if settings.graphics == Graphics::Auto
                    && picked == Some(tier) =>
            {
                (lit(FIELD_HOVER, Color::NONE), ACCENT_SOFT)
            }
            Self::Segment(_) | Self::Choice => {
                (lit(FIELD_HOVER, Color::NONE), Color::NONE)
            }
            Self::Switch if settings.vsync => {
                (lit(ACCENT_HOVER, ACCENT_FILL), ACCENT)
            }
            Self::Switch => (lit(FIELD_HOVER, FIELD), lit(ACCENT, EDGE)),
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

    /// Repaints surfaces whose pointer state or shown preference changed; idle frames write nothing.
    pub(super) fn paint(
        settings: Res<'_, GameSettings>,
        quality: Option<Res<'_, TerrainQuality>>,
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
        let changed = settings.is_changed()
            || quality.as_ref().is_some_and(Res::is_changed);
        let picked = quality.as_deref().copied().map(Graphics::from);
        for (skin, hovered, mut face, mut edge) in &mut surfaces {
            if changed || skin.is_changed() || hovered.is_changed() {
                let (fill, line) = skin.colors(hovered.0, &settings, picked);
                face.set_if_neq(BackgroundColor(fill));
                edge.set_if_neq(BorderColor::all(line));
            }
        }
    }
}
