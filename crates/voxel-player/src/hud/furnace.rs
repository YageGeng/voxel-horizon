//! A furnace screen's row and gauges: the flame shows how much of the fuel is left and the
//! arrow fills as the ingredient cooks, like vanilla `AbstractFurnaceScreen`.
use bevy::prelude::*;
use voxel_inventory::Section;
use voxel_ui::theme::{ACCENT, EDGE, RAIL, TEXT_DIM};
use voxel_world::Furnaces;

use super::InventoryHud;
use crate::menu::{InventoryMenu, MenuBlock};

/// What part of the open furnace's state a node fills.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) enum FurnaceGauge {
    /// The flame's fill; its height follows the fuel left while lit.
    Flame,
    /// The arrow's fill; its width follows the cooking progress.
    Progress,
}

impl FurnaceGauge {
    /// Color of the burning flame.
    const FIRE: Color = Color::srgb(0.86, 0.45, 0.16);

    /// Appends the furnace's row to `parent`: the ingredient over the flame over the fuel,
    /// the progress arrow and the result, from the first three of `sections`.
    pub(super) fn row(
        commands: &mut Commands<'_, '_>,
        parent: Entity,
        sections: &'static [Section],
    ) {
        let [ingredient, fuel, result, ..] = sections else {
            tracing::error!("a furnace screen needs three furnace sections");
            return;
        };
        let row = commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(14),
                    ..default()
                },
                ChildOf(parent),
            ))
            .id();
        let column = commands
            .spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: px(4),
                    ..default()
                },
                ChildOf(row),
            ))
            .id();
        // One-cell grids, since a cell's capped size does not hold along a column's main axis.
        InventoryHud::grid(commands, column, 0, ingredient, 1);
        commands.spawn((
            Pickable::IGNORE,
            Node {
                width: px(16),
                height: px(16),
                // Keep 14 pixels inside the border for the stepped fuel gauge.
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                justify_content: JustifyContent::FlexEnd,
                flex_direction: FlexDirection::Column,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(RAIL),
            BorderColor::all(EDGE),
            ChildOf(column),
            children![(
                Self::Flame,
                Name::new("Furnace flame"),
                Node {
                    width: percent(100),
                    height: percent(0),
                    ..default()
                },
                BackgroundColor(Self::FIRE),
            )],
        ));
        InventoryHud::grid(commands, column, 1, fuel, 1);
        // The dim arrow, with a bright copy clipped to the progress on top of it.
        let arrow = InventoryHud::arrow(commands, row, TEXT_DIM);
        let fill = commands
            .spawn((
                Self::Progress,
                Name::new("Furnace progress"),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    width: percent(0),
                    height: percent(100),
                    overflow: Overflow::clip(),
                    ..default()
                },
                ChildOf(arrow),
            ))
            .id();
        InventoryHud::arrow(commands, fill, ACCENT);
        InventoryHud::grid(commands, row, 2, result, 1);
    }

    /// Fills the open furnace's flame like vanilla `getLitProgress`, a whole pixel of its 14
    /// at least while lit, and its arrow like `getBurnProgress`, in its 24 pixels.
    pub(crate) fn refresh(
        menu: Res<'_, InventoryMenu>,
        furnaces: Res<'_, Furnaces>,
        mut gauges: Query<'_, '_, (&Self, &mut Node)>,
    ) {
        let Some(MenuBlock::Furnace(id)) = menu.block() else {
            return;
        };
        let Some(furnace) = furnaces.get(id) else {
            return;
        };
        let flame = if furnace.is_lit() {
            ((furnace.lit_progress() * 13.).ceil() + 1.) / 14.
        } else {
            0.
        };
        let progress = (furnace.cooking_progress() * 24.).ceil() / 24.;
        for (gauge, node) in &mut gauges {
            let fill = match gauge {
                Self::Flame => flame,
                Self::Progress => progress,
            };
            // Writes only a new size, so an unchanged gauge does not relayout the screen.
            node.map_unchanged(|node| match gauge {
                Self::Flame => &mut node.height,
                Self::Progress => &mut node.width,
            })
            .set_if_neq(percent(fill * 100.));
        }
    }
}
