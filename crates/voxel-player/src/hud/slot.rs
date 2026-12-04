//! Shared inventory slot rendering for the hotbar and open panel.
use crate::theme::{ACCENT, EDGE, FIELD, FIELD_HOVER, TEXT_DIM};
use crate::{
    HotbarSelection, Inventory, ItemStack,
    menu::{InventoryMenu, Slot},
};
use bevy::picking::pointer::PointerId;
use bevy::prelude::*;
use voxel_assets::ItemIcons;

/// References to a cell's retained icon and quantity label.
struct Widgets {
    icon: Entity,
    count: Entity,
}

/// The same inventory index may have a HUD cell and a panel cell at the same time.
#[derive(Component)]
pub struct InventorySlot {
    slot: Slot,
    panel: bool,
    widgets: Widgets,
}

/// Last contents presented by this cell. Amount-only changes reuse the icon.
#[derive(Component, Default)]
pub(crate) struct Displayed(Option<ItemStack>);

impl InventorySlot {
    /// Returns the player inventory index of a panel cell, including its hotbar row.
    #[must_use]
    pub const fn panel_index(&self) -> Option<usize> {
        match self.panel_slot() {
            Some(Slot::Player(index)) => Some(index),
            _ => None,
        }
    }

    /// Returns the chest-local index for an interactive chest cell.
    #[must_use]
    pub const fn chest_index(&self) -> Option<usize> {
        match self.panel_slot() {
            Some(Slot::Chest(index)) => Some(index),
            _ => None,
        }
    }

    /// Hit testing includes both containers and excludes the separate HUD.
    pub(crate) const fn panel_slot(&self) -> Option<Slot> {
        if self.panel { Some(self.slot) } else { None }
    }

    /// Spawns a square cell with independent overlays for the key and amount: a rounded,
    /// outlined well in the panel, a bevelled inset on the HUD.
    pub(super) fn spawn(
        commands: &mut Commands<'_, '_>,
        slot: Slot,
        panel: bool,
    ) -> Entity {
        let icon = commands
            .spawn((
                ImageNode::default(),
                Visibility::Hidden,
                Node {
                    width: percent(83),
                    height: percent(83),
                    ..default()
                },
            ))
            .id();
        let count = super::InventoryHud::quantity_label(commands);
        let (label, index) = match slot {
            Slot::Player(index) => {
                (if panel { "Inventory" } else { "Hotbar" }, index)
            }
            Slot::Chest(index) => ("Chest", index),
        };
        let cell = commands
            .spawn((
                Name::new(format!("{} slot {}", label, index + 1)),
                Self {
                    slot,
                    panel,
                    widgets: Widgets { icon, count },
                },
                Displayed::default(),
                Node {
                    width: Val::VMin(9.),
                    height: Val::VMin(9.),
                    max_width: px(42),
                    max_height: px(42),
                    border: UiRect::all(px(if panel { 1. } else { 2. })),
                    border_radius: if panel {
                        BorderRadius::all(px(3))
                    } else {
                        BorderRadius::ZERO
                    },
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                Self::background(panel, false),
                Self::edge(panel, false),
            ))
            .id();
        commands.entity(cell).add_child(icon);
        if matches!(slot, Slot::Player(i) if i < Inventory::HOTBAR) {
            let digit = commands
                .spawn((
                    Text::new((index + 1).to_string()),
                    TextFont::from_font_size(11.),
                    TextColor(if panel {
                        TEXT_DIM
                    } else {
                        Color::srgba(1., 1., 1., 0.88)
                    }),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(2),
                        top: px(0),
                        ..default()
                    },
                ))
                .id();
            // Only the HUD digit needs a shadow to read against the world.
            if !panel {
                commands.entity(digit).insert(TextShadow::default());
            }
            commands.entity(cell).add_child(digit);
        }
        commands.entity(cell).add_child(count);
        cell
    }

    /// Outline of a cell; `marked` is the panel's gesture source or the HUD's selected slot.
    /// HUD cells keep a top-left shadow and bottom-right highlight for their inset edge.
    fn edge(panel: bool, marked: bool) -> BorderColor {
        match (panel, marked) {
            (true, true) => BorderColor::all(ACCENT),
            (true, false) => BorderColor::all(EDGE),
            (false, true) => BorderColor::all(Color::WHITE),
            (false, false) => {
                let shadow = Color::srgba(0.1, 0.1, 0.1, 0.90);
                let light = Color::srgba(0.85, 0.85, 0.85, 0.76);
                BorderColor {
                    left: shadow,
                    top: shadow,
                    right: light,
                    bottom: light,
                }
            }
        }
    }

    /// The panel lights the cell under the pointer without repainting other cells.
    fn background(panel: bool, hovered: bool) -> BackgroundColor {
        BackgroundColor(match (panel, hovered) {
            (true, true) => FIELD_HOVER,
            (true, false) => FIELD,
            (false, _) => Color::srgba(0.24, 0.24, 0.24, 0.70),
        })
    }

    /// Synchronizes slots when inventory or selection changes. Unchanged stacks do no text or image work.
    pub(crate) fn refresh(
        inventory: Res<'_, Inventory>,
        chests: Res<'_, voxel_world::Chests>,
        selected: Res<'_, HotbarSelection>,
        menu: Res<'_, InventoryMenu>,
        mut slots: Query<'_, '_, (&Self, &mut Displayed, &mut BorderColor)>,
        mut content: SlotContents<'_, '_>,
    ) {
        if !(inventory.is_changed()
            || selected.is_changed()
            || menu.is_changed()
            || menu.chest().is_some() && chests.is_changed())
        {
            return;
        }
        let dragging = menu.dragged().map(|(index, _)| index);
        let chest = menu.chest().and_then(|id| chests.get(id));
        for (slot, mut displayed, mut edge) in &mut slots {
            let marked = if slot.panel {
                menu.source() == Some(slot.slot)
            } else {
                slot.slot == Slot::Player(selected.index())
            };
            edge.set_if_neq(Self::edge(slot.panel, marked));
            // The preview draws the source once while its actual stack stays in the bag.
            let stack = slot
                .slot
                .stack(&inventory, chest)
                .filter(|_| dragging != Some(slot.slot));
            if !displayed.is_added() && displayed.0 == stack {
                continue;
            }
            if displayed.is_added()
                || displayed.0.map(|s| s.item) != stack.map(|s| s.item)
            {
                let handle =
                    stack.and_then(|s| content.icons.as_ref()?.get(s.item));
                if let Ok((mut image, mut visible)) =
                    content.images.get_mut(slot.widgets.icon)
                {
                    if let Some(handle) = handle {
                        image.image = handle.clone();
                        *visible = Visibility::Inherited;
                    } else {
                        *visible = Visibility::Hidden;
                    }
                }
            }
            if let Ok(mut text) = content.labels.get_mut(slot.widgets.count) {
                let amount = stack
                    .filter(|s| s.count > 1)
                    .map_or_else(String::new, |s| s.count.to_string());
                text.set_if_neq(Text(amount));
            }
            displayed.0 = stack;
        }
    }

    /// Highlights only the panel cell the mouse entered, including its icon and label.
    pub(crate) fn enter(
        event: On<'_, '_, PointerEnter>,
        mut cells: Query<'_, '_, (&Self, &mut BackgroundColor)>,
    ) {
        if event.pointer.id == PointerId::Mouse
            && let Ok((slot, mut background)) = cells.get_mut(event.entity)
            && slot.panel
        {
            background.set_if_neq(Self::background(true, true));
        }
    }

    /// Restores the recessed background when the mouse leaves the entire cell.
    pub(crate) fn leave(
        event: On<'_, '_, PointerLeave>,
        mut cells: Query<'_, '_, (&Self, &mut BackgroundColor)>,
    ) {
        if event.pointer.id == PointerId::Mouse
            && let Ok((slot, mut background)) = cells.get_mut(event.entity)
            && slot.panel
        {
            background.set_if_neq(Self::background(true, false));
        }
    }
}

/// Child components updated together from the shared inventory.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct SlotContents<'w, 's> {
    icons: Option<Res<'w, ItemIcons>>,
    images: Query<'w, 's, (&'static mut ImageNode, &'static mut Visibility)>,
    labels: Query<'w, 's, &'static mut Text>,
}
