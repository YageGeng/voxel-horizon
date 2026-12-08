//! Crosshair, persistent nine-cell hotbar and the modal storage grid.
mod furnace;
mod hotbar;
mod perspective;
mod preview;
mod slot;

use crate::Inventory;
use crate::inventory::InventoryFull;
use crate::menu::{InventoryMenu, MenuLayout, Slot};
use crate::settings::LocalizedText;
use crate::theme::{ACCENT, GlassScreen, TEXT_BRIGHT, TEXT_DIM, glass, popup};
use bevy::prelude::*;
use voxel_assets::GameState;
use voxel_inventory::{MenuSlot, Section, SectionKind};

pub(crate) use furnace::FurnaceGauge;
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

/// The HUD's off-hand cell, shown only while the off hand holds something.
#[derive(Component)]
pub(crate) struct OffhandSlot;

impl OffhandSlot {
    /// Shows the cell while the off hand holds a stack and hides it once it empties.
    pub(crate) fn follow(
        inventory: Res<'_, Inventory>,
        mut cells: Query<'_, '_, &mut Visibility, With<Self>>,
    ) {
        let shown = inventory.stack(Inventory::OFFHAND).is_some();
        for mut visibility in &mut cells {
            visibility.set_if_neq(if shown {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
    }
}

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
        // The hotbar's glass frame, which the off-hand cell shares.
        let frame = Node {
            padding: UiRect::all(px(4)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(6)),
            ..default()
        };
        let bar = commands
            .spawn((
                Node {
                    column_gap: px(3),
                    ..frame.clone()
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
        // The off hand floats left of the bar, so the bar stays centred whether it shows.
        let offhand = commands
            .spawn((
                Name::new("Off hand slot"),
                OffhandSlot,
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    right: percent(100),
                    margin: UiRect::right(px(8)),
                    ..frame
                },
                glass(12.),
                ChildOf(bar),
            ))
            .id();
        let slot = InventorySlot::spawn(
            &mut commands,
            Slot::Player(Inventory::OFFHAND),
            None,
        );
        commands.entity(offhand).add_child(slot);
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
    /// under its heading, a crafting result in one row with its grid and an arrow, and a
    /// furnace's slots in one row with its flame and progress arrow, like vanilla screens.
    pub(crate) fn panel(
        commands: &mut Commands<'_, '_>,
        layout: &MenuLayout,
    ) -> Entity {
        let screen =
            GlassScreen::spawn(commands, layout.title, layout.title, Val::Auto);
        commands.entity(screen.panel).insert(MenuFrame);
        if layout.furnace {
            FurnaceGauge::row(commands, screen.panel, layout.sections);
        }
        // The crafting row draws the off hand at its start.
        let offhand = layout.offhand();
        // The furnace row draws the furnace's three sections.
        let mut sections = layout
            .sections
            .iter()
            .enumerate()
            .skip(if layout.furnace { 3 } else { 0 });
        while let Some((index, section)) = sections.next() {
            if offhand.is_some_and(|slot| slot.section == index) {
                continue;
            }
            if let Some(heading) = layout.heading(index) {
                screen.heading(commands, heading);
            }
            let SectionKind::Result { width } = section.kind else {
                Self::grid(
                    commands,
                    screen.panel,
                    index,
                    section,
                    Inventory::HOTBAR,
                );
                continue;
            };
            let row = commands
                .spawn((
                    Node {
                        align_items: AlignItems::Center,
                        column_gap: px(14),
                        ..default()
                    },
                    ChildOf(screen.panel),
                ))
                .id();
            if let Some(slot) = offhand {
                let cell = InventorySlot::spawn(
                    commands,
                    Slot::Player(Inventory::OFFHAND),
                    Some(slot),
                );
                commands.entity(row).add_child(cell);
            }
            // The grid's section follows its result.
            if let Some((grid, cells)) = sections.next() {
                Self::grid(commands, row, grid, cells, width);
            }
            Self::arrow(commands, row, TEXT_DIM);
            let result = InventorySlot::spawn(
                commands,
                Slot::at(section, 0),
                Some(MenuSlot {
                    section: index,
                    index: 0,
                }),
            );
            commands.entity(row).add_child(result);
        }
        CarriedPreview::spawn(commands, screen.overlay);
        ItemTooltip::spawn(commands, screen.overlay);
        screen.overlay
    }

    /// Appends `section`, the menu's `index`th, to `parent` as rows of `width` cells.
    fn grid(
        commands: &mut Commands<'_, '_>,
        parent: Entity,
        index: usize,
        section: &'static Section,
        width: usize,
    ) {
        let grid = commands
            .spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(3),
                    ..default()
                },
                ChildOf(parent),
            ))
            .id();
        for start in section.cells.clone().step_by(width) {
            let row = commands
                .spawn((
                    Node {
                        column_gap: px(3),
                        ..default()
                    },
                    ChildOf(grid),
                ))
                .id();
            for cell in start..(start + width).min(section.cells.end) {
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

    /// Appends an arrow in `color` from a crafting grid or furnace to its result: a shaft
    /// and a chevron head drawn with borders, since the player's chosen font may lack an
    /// arrow glyph. Its fixed size lets a clipped copy line up over it.
    fn arrow(
        commands: &mut Commands<'_, '_>,
        parent: Entity,
        color: Color,
    ) -> Entity {
        commands
            .spawn((
                Pickable::IGNORE,
                Node {
                    width: px(22),
                    height: px(14),
                    flex_shrink: 0.,
                    align_items: AlignItems::Center,
                    ..default()
                },
                ChildOf(parent),
                children![
                    (
                        Node {
                            width: px(18),
                            height: px(3),
                            ..default()
                        },
                        BackgroundColor(color),
                    ),
                    (
                        Node {
                            width: px(10),
                            height: px(10),
                            margin: UiRect::left(px(-9)),
                            border: UiRect {
                                top: px(3),
                                right: px(3),
                                ..default()
                            },
                            ..default()
                        },
                        BorderColor::all(color),
                        UiTransform {
                            rotation: Rot2::degrees(45.),
                            ..default()
                        },
                    ),
                ],
            ))
            .id()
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
