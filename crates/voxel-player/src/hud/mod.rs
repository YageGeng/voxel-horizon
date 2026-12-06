//! Crosshair, persistent nine-cell hotbar and the modal storage grid.
mod hotbar;
mod perspective;
mod preview;
mod slot;

use crate::Inventory;
use crate::inventory::InventoryFull;
use crate::menu::{InventoryMenu, MenuLayout, Slot};
use crate::settings::LocalizedText;
use crate::theme::{ACCENT, GlassScreen, TEXT_BRIGHT, glass, popup};
use bevy::prelude::*;
use voxel_assets::GameState;
use voxel_inventory::{MenuSlot, Section};

pub(crate) use hotbar::HotbarControls;
pub use hotbar::HotbarSelection;
pub(crate) use perspective::PerspectiveHud;
pub(crate) use preview::{CarriedPreview, ItemTooltip};
pub use slot::InventorySlot;

/// Marks the crosshair that disappears while the inventory has focus.
#[derive(Component)]
pub(crate) struct InventoryHud;

/// Marks a menu's panel, inside which a click between slots does nothing; beyond it, a click
/// throws the carried stack.
#[derive(Component)]
pub(crate) struct MenuFrame;

impl InventoryHud {
    /// Spawns the same bottom-right quantity label for slots and the carried stack.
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
                    padding: UiRect::all(px(4)),
                    column_gap: px(3),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                glass(12.),
            ))
            .id();
        commands.entity(root).add_child(bar);
        for index in 0..Inventory::HOTBAR {
            let slot =
                InventorySlot::spawn(&mut commands, Slot::Player(index), None);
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
        // Four ticks around an open center and a cyan dot, outlined dark so they read on snow
        // and sky alike: left, top, width and height from the screen center.
        for (left, top, width, height, color) in [
            (-9., -1., 6., 2., TEXT_BRIGHT),
            (3., -1., 6., 2., TEXT_BRIGHT),
            (-1., -9., 2., 6., TEXT_BRIGHT),
            (-1., 3., 2., 6., TEXT_BRIGHT),
            (-1., -1., 2., 2., ACCENT),
        ] {
            commands.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(left),
                    top: px(top),
                    width: px(width),
                    height: px(height),
                    ..default()
                },
                BackgroundColor(color),
                BoxShadow::new(
                    Color::srgba(0., 0., 0., 0.5),
                    px(0),
                    px(0),
                    px(1),
                    px(0),
                ),
                ChildOf(crosshair),
            ));
        }
        commands.spawn((
            DespawnOnExit(GameState::InGame),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                bottom: px(68),
                width: percent(100),
                justify_content: JustifyContent::Center,
                ..default()
            },
            children![(
                FullNotice::default(),
                Visibility::Hidden,
                Pickable::IGNORE,
                LocalizedText("hud.inventory_full"),
                TextFont::from_font_size(15.),
                Node {
                    padding: UiRect::axes(px(10), px(4)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
                popup(),
            )],
        ));
    }

    /// Builds `layout`'s screen on demand on the shared glass screen: each section a grid
    /// under its heading.
    pub(crate) fn panel(
        commands: &mut Commands<'_, '_>,
        layout: &MenuLayout,
    ) -> Entity {
        let screen =
            GlassScreen::spawn(commands, layout.title, layout.title, Val::Auto);
        commands.entity(screen.panel).insert(MenuFrame);
        for (index, section) in layout.sections.iter().enumerate() {
            if let Some(&Some(heading)) = layout.headings.get(index) {
                screen.heading(commands, heading);
            }
            Self::grid(commands, screen.panel, index, section);
        }
        CarriedPreview::spawn(commands, screen.overlay);
        ItemTooltip::spawn(commands, screen.overlay);
        screen.overlay
    }

    /// Appends `section`, the menu's `index`th, as nine-wide rows of cells.
    fn grid(
        commands: &mut Commands<'_, '_>,
        panel: Entity,
        index: usize,
        section: &Section,
    ) {
        let grid = commands
            .spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(3),
                    ..default()
                },
                ChildOf(panel),
            ))
            .id();
        for start in section.cells.clone().step_by(Inventory::HOTBAR) {
            let row = commands
                .spawn((
                    Node {
                        column_gap: px(3),
                        ..default()
                    },
                    ChildOf(grid),
                ))
                .id();
            for cell in
                start..(start + Inventory::HOTBAR).min(section.cells.end)
            {
                let slot = MenuSlot {
                    section: index,
                    index: cell - section.cells.start,
                };
                let cell = InventorySlot::spawn(
                    commands,
                    Slot::at(section, cell),
                    Some(slot),
                );
                commands.entity(row).add_child(cell);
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
