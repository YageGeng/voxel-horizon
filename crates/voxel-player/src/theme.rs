//! The look shared by full-window screens: dark glass lit by cyan, with a targeting frame.

use bevy::prelude::*;
use voxel_assets::GameState;

use crate::settings::LocalizedText;

/// Dims the world behind a screen with a cold tint.
const BACKDROP: Color = Color::srgba(0.01, 0.02, 0.05, 0.72);
/// Panel glass at its top edge, fading to [`GLASS_LOW`]. Surfaces that hide what is behind
/// them stay fully opaque: blending happens in linear light, where even 2% of a bright pixel
/// shows through a dark face.
const GLASS_HIGH: Color = Color::srgb(0.07, 0.11, 0.17);
/// Panel glass at its bottom edge.
const GLASS_LOW: Color = Color::srgb(0.03, 0.05, 0.09);
/// Glass behind popups such as open lists and item names.
pub(crate) const POPUP: Color = Color::srgb(0.04, 0.07, 0.11);
/// Cyan light for marks, active outlines and values.
pub(crate) const ACCENT: Color = Color::srgb(0.36, 0.86, 1.0);
/// Accent fill dark enough for light text on top.
pub(crate) const ACCENT_FILL: Color = Color::srgba(0.10, 0.50, 0.70, 0.95);
/// Accent fill under the pointer.
pub(crate) const ACCENT_HOVER: Color = Color::srgba(0.16, 0.62, 0.84, 1.0);
/// Outline of a choice that is in effect without being chosen.
pub(crate) const ACCENT_SOFT: Color = Color::srgba(0.36, 0.86, 1.0, 0.5);
/// Soft halo around lit parts.
pub(crate) const GLOW: Color = Color::srgba(0.30, 0.80, 1.0, 0.22);
/// Headings and text on filled controls.
pub(crate) const TEXT_BRIGHT: Color = Color::srgb(0.93, 0.97, 1.0);
/// Row names and list entries.
pub(crate) const TEXT: Color = Color::srgb(0.74, 0.82, 0.89);
/// Captions and hints.
pub(crate) const TEXT_DIM: Color = Color::srgb(0.46, 0.56, 0.65);
/// Hairlines and resting outlines.
pub(crate) const EDGE: Color = Color::srgba(0.45, 0.78, 1.0, 0.24);
/// Unlit slider rail.
pub(crate) const RAIL: Color = Color::srgba(1.0, 1.0, 1.0, 0.12);
/// Resting control face and empty item well.
pub(crate) const FIELD: Color = Color::srgba(0.55, 0.80, 1.0, 0.06);
/// Control face or item well under the pointer.
pub(crate) const FIELD_HOVER: Color = Color::srgba(0.36, 0.86, 1.0, 0.14);
/// Text reporting a failure.
pub(crate) const WARNING: Color = Color::srgb(1.0, 0.56, 0.48);
/// Row face under the pointer.
pub(crate) const ROW_HOVER: Color = Color::srgba(0.36, 0.86, 1.0, 0.05);

/// Face of a glass panel or bar: the panel gradient, a faint cyan edge and a halo `glow`
/// pixels wide.
pub(crate) fn glass(glow: f32) -> impl Bundle {
    (
        BackgroundGradient::from(LinearGradient::to_bottom(vec![
            ColorStop::new(GLASS_HIGH, percent(0)),
            ColorStop::new(GLASS_LOW, percent(100)),
        ])),
        BorderColor::all(EDGE),
        BoxShadow::new(GLOW, px(0), px(0), px(0), px(glow)),
    )
}

/// Colors of a small floating label such as a hint or an item name.
pub(crate) fn popup() -> impl Bundle {
    (
        BackgroundColor(POPUP),
        BorderColor::all(ACCENT_SOFT),
        BoxShadow::new(GLOW, px(0), px(0), px(0), px(10)),
        TextColor(TEXT_BRIGHT),
    )
}

/// A full-window screen: a dimmed backdrop holding one titled glass panel.
pub(crate) struct GlassScreen {
    /// The backdrop; despawning it closes the screen.
    pub(crate) overlay: Entity,
    /// The panel that content is appended to, below the title.
    pub(crate) panel: Entity,
}

impl GlassScreen {
    /// Spawns a clear screen named `name` over the whole window, above the HUD, that
    /// centres what it holds and goes with the world.
    pub(crate) fn overlay<'a>(
        commands: &'a mut Commands<'_, '_>,
        name: &'static str,
    ) -> EntityCommands<'a> {
        commands.spawn((
            Name::new(name),
            DespawnOnExit(GameState::InGame),
            GlobalZIndex(10),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
    }

    /// Spawns a screen named `name` whose panel is `width` wide, headed by the translated
    /// `title` and a fading accent line.
    pub(crate) fn spawn(
        commands: &mut Commands<'_, '_>,
        name: &'static str,
        title: &'static str,
        width: Val,
    ) -> Self {
        let overlay = Self::overlay(commands, name)
            .insert(BackgroundColor(BACKDROP))
            .id();
        let panel = commands
            .spawn((
                Node {
                    width,
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(px(24), px(12)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                glass(32.),
                ChildOf(overlay),
            ))
            .id();
        // Bright brackets on the four corners, like a targeting frame.
        for (left, top) in
            [(true, true), (false, true), (true, false), (false, false)]
        {
            let side = |near: bool| if near { px(-1) } else { Val::Auto };
            let line = |on: bool| px(if on { 2. } else { 0. });
            commands.spawn((
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: side(left),
                    right: side(!left),
                    top: side(top),
                    bottom: side(!top),
                    width: px(14),
                    height: px(14),
                    border: UiRect::new(
                        line(left),
                        line(!left),
                        line(top),
                        line(!top),
                    ),
                    ..default()
                },
                BorderColor::all(ACCENT),
                ChildOf(panel),
            ));
        }
        commands.spawn((
            Node {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(24),
                ..default()
            },
            ChildOf(panel),
            children![
                (
                    LocalizedText(title),
                    TextFont::from_font_size(20.),
                    TextColor(TEXT_BRIGHT),
                ),
                (
                    Text::new("VOXEL HORIZON"),
                    TextFont::from_font_size(11.),
                    TextColor(TEXT_DIM),
                ),
            ],
        ));
        // A hairline that fades out to the right under the title.
        commands.spawn((
            Node {
                height: px(1),
                margin: UiRect::vertical(px(6)),
                ..default()
            },
            BackgroundGradient::from(LinearGradient::to_right(vec![
                ColorStop::new(ACCENT, percent(0)),
                ColorStop::new(ACCENT.with_alpha(0.), percent(100)),
            ])),
            ChildOf(panel),
        ));
        Self { overlay, panel }
    }

    /// Appends a small accent heading with a hairline filling the rest of the row.
    pub(crate) fn heading(
        &self,
        commands: &mut Commands<'_, '_>,
        key: &'static str,
    ) {
        commands.spawn((
            Node {
                align_items: AlignItems::Center,
                column_gap: px(10),
                margin: UiRect::new(px(0), px(0), px(4), px(4)),
                ..default()
            },
            ChildOf(self.panel),
            children![
                (
                    LocalizedText(key),
                    TextFont::from_font_size(12.),
                    TextColor(ACCENT),
                ),
                (
                    Node {
                        flex_grow: 1.,
                        height: px(1),
                        ..default()
                    },
                    BackgroundColor(EDGE),
                ),
            ],
        ));
    }
}
