//! Crosshair and selected block label.

use bevy::prelude::*;
use voxel_assets::{Blocks, Hotbar};

use crate::HotbarSelection;

/// The text showing the selected block.
#[derive(Clone, Copy, Component, Debug, Default)]
pub(crate) struct HotbarLabel;

impl HotbarLabel {
    /// Spawns the crosshair and the hotbar label.
    pub(crate) fn spawn(mut commands: Commands<'_, '_>) {
        let bar = |width: f32, height: f32| {
            (
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(50),
                    top: percent(50),
                    width: px(width),
                    height: px(height),
                    margin: UiRect {
                        left: px(-width / 2.0),
                        top: px(-height / 2.0),
                        ..default()
                    },
                    ..default()
                },
                BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.8)),
            )
        };
        commands.spawn(bar(2.0, 16.0));
        commands.spawn(bar(16.0, 2.0));
        commands.spawn((
            HotbarLabel,
            Text::new(""),
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                bottom: px(12),
                ..default()
            },
        ));
    }

    /// Shows the selected block's name; does work only when the selection
    /// changed or a label was just spawned, and never touches an unchanged
    /// label (no needless text relayout).
    pub(crate) fn refresh(
        selection: Res<'_, HotbarSelection>,
        hotbar: Res<'_, Hotbar>,
        blocks: Res<'_, Blocks>,
        mut labels: Query<'_, '_, (&mut Text, Ref<'_, HotbarLabel>)>,
    ) {
        let fresh = labels.iter().any(|(_, label)| label.is_added());
        if !selection.is_changed() && !fresh {
            return;
        }
        let name = hotbar
            .0
            .get(selection.0)
            // The label shows the path only: `horizon:stone` reads `stone`.
            .map_or("", |b| blocks.0.block(*b).name.path());
        let label = Text(format!("[{}] {}", selection.0 + 1, name));
        for (mut text, _) in &mut labels {
            text.set_if_neq(label.clone());
        }
    }
}
