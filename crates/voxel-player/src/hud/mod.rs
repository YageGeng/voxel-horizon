//! Crosshair, persistent nine-cell hotbar and the modal storage grid.
mod hotbar;
mod perspective;
mod preview;
mod slot;

use crate::Inventory;
use crate::inventory::InventoryFull;
use crate::menu::{InventoryMenu, Slot};
use bevy::prelude::*;
use voxel_assets::GameState;

pub(crate) use hotbar::HotbarControls;
pub use hotbar::HotbarSelection;
pub(crate) use perspective::PerspectiveHud;
pub(crate) use preview::DragPreview;
pub use slot::InventorySlot;

/// Marks the crosshair that disappears while the inventory has focus.
#[derive(Component)]
pub(crate) struct InventoryHud;

impl InventoryHud {
    /// Spawns the same bottom-right quantity label for slots and the dragged item.
    fn quantity_label(commands: &mut Commands<'_, '_>) -> Entity {
        commands
            .spawn((
                Text::default(),
                Pickable::IGNORE,
                TextFont::from_font_size(16.),
                TextShadow::default(),
                Node {
                    position_type: PositionType::Absolute,
                    right: px(1),
                    bottom: px(0),
                    ..default()
                },
            ))
            .id()
    }

    /// Spawns the permanent HUD once per game.
    pub(crate) fn spawn(mut commands: Commands<'_, '_>) {
        let root = commands
            .spawn((
                Name::new("Survival hotbar"),
                DespawnOnExit(GameState::InGame),
                Node {
                    position_type: PositionType::Absolute,
                    bottom: px(5),
                    width: percent(100),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
            ))
            .id();
        let bar = commands
            .spawn((
                Node {
                    border: UiRect::all(px(2)),
                    ..default()
                },
                BorderColor::all(Color::srgb_u8(20, 20, 20)),
                BackgroundColor(Color::srgba(0.08, 0.08, 0.08, 0.76)),
            ))
            .id();
        commands.entity(root).add_child(bar);
        for index in 0..Inventory::HOTBAR {
            let slot =
                InventorySlot::spawn(&mut commands, Slot::Player(index), false);
            commands.entity(bar).add_child(slot);
        }
        let crosshair = commands
            .spawn((
                Self,
                DespawnOnExit(GameState::InGame),
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(50),
                    top: percent(50),
                    ..default()
                },
            ))
            .id();
        for (w, h) in [(2., 16.), (16., 2.)] {
            let line = commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(-w / 2.),
                        top: px(-h / 2.),
                        width: px(w),
                        height: px(h),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(1., 1., 1., 0.85)),
                ))
                .id();
            commands.entity(crosshair).add_child(line);
        }
        commands.spawn((
            FullNotice::default(),
            DespawnOnExit(GameState::InGame),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                bottom: px(56),
                width: percent(100),
                justify_content: JustifyContent::Center,
                ..default()
            },
            children![(
                Text::new("Inventory full"),
                TextFont::from_font_size(17.),
                TextShadow::default()
            )],
        ));
    }

    /// Builds the modal grid on demand, with storage above the same nine hotbar slots.
    pub(crate) fn panel(
        commands: &mut Commands<'_, '_>,
        chest: bool,
    ) -> Entity {
        let overlay = commands
            .spawn((
                Name::new(if chest {
                    "Chest screen"
                } else {
                    "Inventory screen"
                }),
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
                BackgroundColor(Color::srgba(0.02, 0.015, 0.025, 0.58)),
            ))
            .id();
        let frame = commands
            .spawn((
                Node {
                    border: UiRect::all(px(2)),
                    ..default()
                },
                BorderColor::all(Color::srgb_u8(21, 21, 21)),
            ))
            .id();
        commands.entity(overlay).add_child(frame);
        let panel = commands
            .spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(px(12)),
                    border: UiRect::all(px(3)),
                    ..default()
                },
                BackgroundColor(Color::srgb_u8(198, 198, 198)),
                BorderColor {
                    left: Color::WHITE,
                    top: Color::WHITE,
                    right: Color::srgb_u8(85, 85, 85),
                    bottom: Color::srgb_u8(85, 85, 85),
                },
            ))
            .id();
        commands.entity(frame).add_child(panel);
        if chest {
            Self::section(commands, panel, "Chest", &[0, 9, 18], Slot::Chest);
        }
        Self::section(
            commands,
            panel,
            "Inventory",
            &[9, 18, 27, 0],
            Slot::Player,
        );
        DragPreview::spawn(commands, overlay);
        overlay
    }

    /// Appends one labeled set of nine-wide rows, preserving the storage owner's local indices.
    fn section(
        commands: &mut Commands<'_, '_>,
        panel: Entity,
        label: &'static str,
        starts: &[usize],
        slot: fn(usize) -> Slot,
    ) {
        let title = commands
            .spawn((
                Text::new(label),
                TextFont::from_font_size(19.),
                TextColor(Color::srgb_u8(60, 60, 60)),
                Node {
                    margin: UiRect::bottom(px(7)),
                    ..default()
                },
            ))
            .id();
        commands.entity(panel).add_child(title);
        for &start in starts {
            let row = commands
                .spawn(Node {
                    margin: match slot(start) {
                        Slot::Chest(18) => UiRect::bottom(px(7)),
                        Slot::Player(0) => UiRect::top(px(10)),
                        _ => UiRect::default(),
                    },
                    ..default()
                })
                .id();
            commands.entity(panel).add_child(row);
            for index in start..start + Inventory::HOTBAR {
                let slot = InventorySlot::spawn(commands, slot(index), true);
                commands.entity(row).add_child(slot);
            }
        }
    }

    /// Hides the crosshair while the pointer is used for inventory management.
    pub(crate) fn focus(
        menu: Res<'_, InventoryMenu>,
        mut crosshair: Query<'_, '_, &mut Visibility, With<Self>>,
    ) {
        for mut visible in &mut crosshair {
            visible.set_if_neq(if menu.is_open() {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            });
        }
    }
}

/// Timed feedback while nearby ground items cannot fit in the inventory.
#[derive(Component, Default)]
pub(crate) struct FullNotice(Option<Timer>);

impl FullNotice {
    /// A second rejected pickup restarts the notice without allocating another UI node.
    pub(crate) fn update(
        mut events: MessageReader<'_, '_, InventoryFull>,
        time: Res<'_, Time>,
        notice: Single<'_, '_, (&mut Self, &mut Visibility)>,
    ) {
        let (mut notice, mut visibility) = notice.into_inner();
        if events.read().count() != 0 {
            notice.0 = Some(Timer::from_seconds(1.5, TimerMode::Once));
            *visibility = Visibility::Inherited;
        } else if notice.0.is_some()
            && let Some(timer) = &mut notice.0
            && timer.tick(time.delta()).is_finished()
        {
            notice.0 = None;
            *visibility = Visibility::Hidden;
        }
    }
}
