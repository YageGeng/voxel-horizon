//! Translucent mist-grey surfaces, text colors, and the shared modal layout.

use bevy::prelude::*;
use voxel_assets::GameState;

use crate::settings::LocalizedText;

/// Scrim behind a modal panel.
const BACKDROP: Color = Color::srgba(0.07, 0.08, 0.10, 0.36);

// Surface colors.
pub(crate) const PANEL: Color = Color::srgba(0.91, 0.92, 0.94, 0.84);
pub(crate) const HUD_BAR: Color = Color::srgba(0.89, 0.90, 0.92, 0.78);
pub(crate) const SURFACE_RAISED: Color = Color::srgba(0.97, 0.98, 0.99, 0.92);
pub(crate) const SURFACE_HOVER: Color = Color::srgba(1.0, 1.0, 1.0, 0.97);
pub(crate) const FIELD: Color = Color::srgba(0.68, 0.71, 0.75, 0.56);
pub(crate) const FIELD_HOVER: Color = Color::srgba(0.95, 0.96, 0.98, 0.86);
pub(crate) const POPUP: Color = Color::srgba(0.95, 0.96, 0.97, 0.96);
pub(crate) const TOAST: Color = Color::srgba(0.11, 0.13, 0.16, 0.90);
pub(crate) const DEBUG_SURFACE: Color = Color::srgba(0.10, 0.12, 0.15, 0.80);
pub(crate) const ROW_HOVER: Color = Color::srgba(0.12, 0.14, 0.17, 0.06);
pub(crate) const RAIL: Color = Color::srgba(0.12, 0.14, 0.17, 0.16);
pub(crate) const SWITCH_OFF: Color = Color::srgba(0.12, 0.14, 0.17, 0.22);
pub(crate) const SWITCH_OFF_HOVER: Color = Color::srgba(0.12, 0.14, 0.17, 0.30);

// Borders, dividers, and elevation shadows.
pub(crate) const EDGE: Color = Color::srgba(0.12, 0.14, 0.17, 0.20);
pub(crate) const EDGE_STRONG: Color = Color::srgba(0.12, 0.14, 0.17, 0.24);
pub(crate) const EDGE_TOP: Color = Color::srgba(1.0, 1.0, 1.0, 0.68);
pub(crate) const EDGE_SELECTED: Color = Color::srgb(0.14, 0.16, 0.19);
pub(crate) const TOAST_EDGE: Color = Color::srgba(1.0, 1.0, 1.0, 0.14);
pub(crate) const DIVIDER: Color = Color::srgba(0.12, 0.14, 0.17, 0.11);
pub(crate) const SHADOW_PANEL: Color = Color::srgba(0.05, 0.07, 0.10, 0.22);
pub(crate) const SHADOW_BAR: Color = Color::srgba(0.05, 0.07, 0.10, 0.24);
pub(crate) const SHADOW_THUMB: Color = Color::srgba(0.05, 0.07, 0.10, 0.20);

// Text and action colors.
pub(crate) const TEXT_BRIGHT: Color = Color::srgb(0.09, 0.11, 0.13);
pub(crate) const TEXT: Color = Color::srgb(0.18, 0.21, 0.25);
pub(crate) const TEXT_DIM: Color = Color::srgb(0.36, 0.40, 0.46);
pub(crate) const TEXT_ON_DARK: Color = Color::srgb(0.97, 0.98, 0.99);
/// A one-pixel shadow for small labels drawn over the world or item icons.
pub(crate) const TEXT_SHADOW: TextShadow = TextShadow {
    offset: Vec2::ONE,
    color: Color::srgba(0.05, 0.06, 0.08, 0.85),
};
pub(crate) const ACCENT: Color = Color::srgb(0.22, 0.46, 0.35);
pub(crate) const ACCENT_HOVER: Color = Color::srgb(0.18, 0.40, 0.30);
pub(crate) const PRIMARY_FILL: Color = Color::srgb(0.14, 0.16, 0.19);
pub(crate) const PRIMARY_HOVER: Color = Color::srgb(0.21, 0.24, 0.28);
pub(crate) const DANGER_FILL: Color = Color::srgba(0.96, 0.87, 0.87, 0.92);
pub(crate) const DANGER_HOVER: Color = Color::srgba(0.95, 0.80, 0.80, 0.97);
pub(crate) const DANGER_EDGE: Color = Color::srgba(0.73, 0.27, 0.24, 0.48);
pub(crate) const WARNING: Color = Color::srgb(0.66, 0.18, 0.16);
pub(crate) const GHOST_FILL: Color = Color::srgba(0.83, 0.85, 0.88, 0.55);
pub(crate) const GHOST_HOVER: Color = Color::srgba(0.94, 0.95, 0.97, 0.85);

/// Styles a modal or floating panel with a light top border and downward shadow.
pub(crate) fn panel() -> impl Bundle {
    (
        BackgroundColor(PANEL),
        BorderColor {
            top: EDGE_TOP,
            right: EDGE,
            bottom: EDGE,
            left: EDGE,
        },
        BoxShadow::new(SHADOW_PANEL, px(0), px(8), px(0), px(24)),
    )
}

/// Styles the compact frames that hold the persistent HUD slots.
pub(crate) fn hud_bar() -> impl Bundle {
    (
        BackgroundColor(HUD_BAR),
        BorderColor {
            top: EDGE_TOP,
            right: EDGE_STRONG,
            bottom: EDGE_STRONG,
            left: EDGE_STRONG,
        },
        BoxShadow::new(SHADOW_BAR, px(0), px(4), px(0), px(14)),
    )
}

/// Styles a dark floating label for legibility over the world.
pub(crate) fn popup() -> impl Bundle {
    (
        BackgroundColor(TOAST),
        BorderColor::all(TOAST_EDGE),
        BoxShadow::new(SHADOW_BAR, px(0), px(4), px(0), px(12)),
        TextColor(TEXT_ON_DARK),
    )
}

/// A full-window screen with a titled mist-grey panel over a dimmed backdrop.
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
    /// `title` and a divider.
    pub(crate) fn spawn(
        commands: &mut Commands<'_, '_>,
        name: &'static str,
        title: &'static str,
        width: Val,
    ) -> Self {
        let overlay = Self::overlay(commands, name)
            .insert(BackgroundColor(BACKDROP))
            .id();
        let content = commands
            .spawn((
                Node {
                    width,
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(px(24), px(16)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(10)),
                    ..default()
                },
                panel(),
                ChildOf(overlay),
            ))
            .id();
        commands.spawn((
            LocalizedText(title),
            TextFont::from_font_size(19.),
            TextColor(TEXT_BRIGHT),
            ChildOf(content),
        ));
        commands.spawn((
            Node {
                height: px(1),
                margin: UiRect::new(px(0), px(0), px(10), px(10)),
                ..default()
            },
            BackgroundColor(DIVIDER),
            ChildOf(content),
        ));
        Self {
            overlay,
            panel: content,
        }
    }

    /// Appends a small section heading with a hairline filling the rest of the row.
    pub(crate) fn heading(
        &self,
        commands: &mut Commands<'_, '_>,
        key: &'static str,
    ) {
        commands.spawn((
            Node {
                align_items: AlignItems::Center,
                column_gap: px(10),
                margin: UiRect::new(px(0), px(0), px(8), px(4)),
                ..default()
            },
            ChildOf(self.panel),
            children![
                (
                    LocalizedText(key),
                    TextFont::from_font_size(12.),
                    TextColor(TEXT_DIM),
                ),
                (
                    Node {
                        flex_grow: 1.,
                        height: px(1),
                        ..default()
                    },
                    BackgroundColor(DIVIDER),
                ),
            ],
        ));
    }
}
