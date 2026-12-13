//! Cut stone, dark wood and warm metal framing for menus and inventory.

use bevy::prelude::*;
use voxel_state::GameState;

use crate::settings::LocalizedText;

// Cool shadow planes preserve contrast over both snow and unlit caves.
const BACKDROP: Color = Color::srgba(0.03, 0.045, 0.065, 0.54);
pub const PANEL: Color = Color::srgba(0.075, 0.094, 0.116, 0.96);
pub const HUD_BAR: Color = Color::srgba(0.102, 0.094, 0.091, 0.91);
pub const SURFACE_RAISED: Color = Color::srgb_u8(75, 70, 64);
pub const SURFACE_HOVER: Color = Color::srgb_u8(100, 85, 65);
pub const FIELD: Color = Color::srgba(0.065, 0.078, 0.096, 0.88);
pub const FIELD_HOVER: Color = Color::srgb_u8(65, 74, 79);
pub const POPUP: Color = Color::srgb_u8(32, 39, 45);
pub const TOAST: Color = Color::srgba(0.07, 0.08, 0.10, 0.95);
pub const DEBUG_SURFACE: Color = Color::srgba(0.045, 0.061, 0.08, 0.87);
pub const ROW_HOVER: Color = Color::srgba(0.96, 0.73, 0.39, 0.13);
pub const RAIL: Color = Color::srgb_u8(11, 15, 21);
pub const SWITCH_OFF: Color = Color::srgb_u8(65, 72, 76);
pub const SWITCH_OFF_HOVER: Color = Color::srgb_u8(85, 94, 98);

// A bright upper lip and a near-black underside give flat controls a carved edge.
pub const EDGE: Color = Color::srgb_u8(102, 89, 69);
pub const EDGE_STRONG: Color = Color::srgb_u8(153, 120, 78);
pub const EDGE_TOP: Color = Color::srgb_u8(229, 190, 114);
pub const EDGE_SELECTED: Color = Color::srgb_u8(255, 204, 93);
pub const TOAST_EDGE: Color = Color::srgb_u8(157, 125, 80);
pub const DIVIDER: Color = Color::srgba(0.78, 0.66, 0.47, 0.37);
pub const SHADOW_PANEL: Color = Color::srgba(0.015, 0.021, 0.035, 0.56);
pub const SHADOW_BAR: Color = Color::srgba(0.008, 0.013, 0.023, 0.72);
pub const SHADOW_THUMB: Color = Color::srgba(0.05, 0.05, 0.07, 0.46);

// The upstream HUD uses light labels and turquoise highlights over dark plates.
pub const TEXT_BRIGHT: Color = Color::srgb_u8(255, 236, 192);
pub const TEXT: Color = Color::srgb_u8(236, 231, 218);
pub const TEXT_DIM: Color = Color::srgb_u8(193, 193, 177);
pub const TEXT_ON_DARK: Color = Color::srgb_u8(255, 249, 230);
pub const TEXT_SHADOW: TextShadow = TextShadow {
    offset: Vec2::ONE,
    color: Color::srgba(0.01, 0.015, 0.025, 0.95),
};
pub const ACCENT: Color = Color::srgb_u8(35, 167, 163);
pub const ACCENT_HOVER: Color = Color::srgb_u8(70, 193, 180);
pub const PRIMARY_FILL: Color = Color::srgb_u8(26, 94, 91);
pub const PRIMARY_HOVER: Color = Color::srgb_u8(39, 124, 117);
pub const DANGER_FILL: Color = Color::srgb_u8(93, 40, 39);
pub const DANGER_HOVER: Color = Color::srgb_u8(130, 52, 44);
pub const DANGER_EDGE: Color = Color::srgb_u8(176, 94, 66);
pub const WARNING: Color = Color::srgb_u8(255, 154, 115);
pub const GHOST_FILL: Color = Color::srgb_u8(40, 48, 55);
pub const GHOST_HOVER: Color = Color::srgb_u8(54, 65, 71);

/// Styles a modal or floating panel with a light top border and downward shadow.
pub fn panel() -> impl Bundle {
    (
        BackgroundColor(PANEL),
        BorderColor {
            top: EDGE_TOP,
            right: EDGE,
            bottom: SHADOW_BAR,
            left: EDGE,
        },
        BoxShadow::new(SHADOW_PANEL, px(0), px(6), px(0), px(4)),
    )
}

/// Styles the compact frames that hold the persistent HUD slots.
pub fn hud_bar() -> impl Bundle {
    (
        BackgroundColor(HUD_BAR),
        BorderColor {
            top: EDGE_TOP,
            right: EDGE_STRONG,
            bottom: EDGE_STRONG,
            left: EDGE_STRONG,
        },
        BoxShadow::new(SHADOW_BAR, px(0), px(3), px(0), px(2)),
    )
}

/// Styles a dark floating label for legibility over the world.
pub fn popup() -> impl Bundle {
    (
        BackgroundColor(TOAST),
        BorderColor::all(TOAST_EDGE),
        BoxShadow::new(SHADOW_BAR, px(0), px(4), px(0), px(12)),
        TextColor(TEXT_ON_DARK),
    )
}

/// A full-window screen with a titled dark framed panel over a dimmed backdrop.
pub struct GlassScreen {
    /// The backdrop; despawning it closes the screen.
    pub overlay: Entity,
    /// The panel that content is appended to, below the title.
    pub panel: Entity,
}

impl GlassScreen {
    /// Spawns a clear screen named `name` over the whole window, above the HUD, that
    /// centres what it holds and goes with the world.
    pub fn overlay<'a>(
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
    pub fn spawn(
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
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::all(px(2)),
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
    pub fn heading(&self, commands: &mut Commands<'_, '_>, key: &'static str) {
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
