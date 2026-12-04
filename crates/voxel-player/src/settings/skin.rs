//! How each surface of the settings screen answers the pointer and the preferences it shows.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;

use voxel_render::TerrainQuality;

use super::{GameSettings, Graphics};
use crate::theme::{
    ACCENT, ACCENT_FILL, ACCENT_HOVER, ACCENT_SOFT, EDGE, FIELD, FIELD_HOVER,
    ROW_HOVER,
};

/// A surface of the settings screen that lights up under the pointer or when chosen.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
#[require(Hovered, BackgroundColor, BorderColor)]
pub(super) enum Skin {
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
        }
    }

    /// Repaints surfaces whose pointer state or shown preference changed; idle frames write nothing.
    pub(super) fn paint(
        settings: Res<'_, GameSettings>,
        quality: Option<Res<'_, TerrainQuality>>,
        mut surfaces: Query<
            '_,
            '_,
            (
                &Self,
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
            if changed || hovered.is_changed() {
                let (fill, line) = skin.colors(hovered.0, &settings, picked);
                face.set_if_neq(BackgroundColor(fill));
                edge.set_if_neq(BorderColor::all(line));
            }
        }
    }
}
