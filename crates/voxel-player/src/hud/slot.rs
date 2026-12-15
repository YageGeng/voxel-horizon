//! Shared inventory slot rendering for the hotbar and open panel.

use crate::LocalPlayer;
use crate::{
    HotbarSelection, Inventory, ItemStack,
    menu::{InventoryMenu, Slot, SlotStores},
};
use bevy::picking::pointer::PointerId;
use bevy::prelude::*;
use voxel_assets::{IconTint, ItemIcons};
use voxel_inventory::{Item, MenuSlot};
use voxel_render::ShaderOptions;
use voxel_ui::theme::{
    EDGE, EDGE_SELECTED, FIELD, FIELD_HOVER, SURFACE_RAISED, TEXT_DIM,
};
use voxel_world::{ChunkMap, Generator};

/// Viewer-local display state; changing this never dirties the inventory itself.
#[derive(Default, Resource, Eq, PartialEq)]
pub(crate) struct InventoryTint(Option<IconTint>);

impl InventoryTint {
    /// Sample the authoritative column at the player's feet. Re-evaluate stationary
    /// players as well so a late column or a classic-mode toggle refreshes the HUD.
    pub(crate) fn track(
        player: Query<'_, '_, &Transform, With<LocalPlayer>>,
        chunks: Option<Res<'_, ChunkMap>>,
        generator: Option<Res<'_, Generator>>,
        options: Option<Res<'_, ShaderOptions>>,
        mut viewer: ResMut<'_, Self>,
    ) {
        let current = || {
            if options.as_ref().is_some_and(|settings| settings.classic) {
                return None;
            }
            let cell = player.single().ok()?.translation.floor().as_ivec3();
            let biome = chunks.as_ref()?.0.biome(cell.x, cell.z)?;
            let palette = generator.as_ref()?.config().biome_colors.as_ref()?;
            Some(IconTint {
                biome: biome as u8,
                colors: palette[biome].into(),
            })
        };
        viewer.set_if_neq(Self(current()));
    }

    /// Release the previous world's optional images before entering a new palette.
    pub(crate) fn clear(
        mut viewer: ResMut<'_, Self>,
        icons: Option<ResMut<'_, ItemIcons>>,
    ) {
        viewer.0 = None;
        if let Some(mut icons) = icons {
            icons.clear_tints();
        }
    }
}

/// Shared lazy image lookup for slots, menu results and the cursor stack.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct SlotIcons<'w> {
    tint: Res<'w, InventoryTint>,
    icons: Option<ResMut<'w, ItemIcons>>,
    images: Option<ResMut<'w, Assets<Image>>>,
}

impl SlotIcons<'_> {
    /// A new preview is needed even when all stacks are unchanged.
    pub(super) fn changed(&self) -> bool {
        self.tint.is_changed()
    }

    /// Only an actually visible stack can populate this biome's image cache.
    pub(super) fn get(&mut self, item: Item) -> Option<Handle<Image>> {
        let icons = self.icons.as_deref_mut()?;
        match self.images.as_deref_mut() {
            Some(images) => icons.for_biome(item, self.tint.0, images),
            None => icons.get(item).cloned(),
        }
    }
}

/// References to a cell's retained icon, quantity label and wear bar.
struct Widgets {
    icon: Entity,
    count: Entity,
    wear: Entity,
}

/// The same inventory index may have a HUD cell and a panel cell at the same time.
#[derive(Component)]
pub struct InventorySlot {
    /// Where the shown stack lives.
    pub(crate) slot: Slot,
    /// The cell's slot in the open menu; `None` on the HUD hotbar.
    pub(crate) menu: Option<MenuSlot>,
    widgets: Widgets,
}

/// Last contents presented by this cell. Amount-only changes reuse the icon.
#[derive(Component, Default)]
pub(crate) struct Displayed(pub(super) Option<ItemStack>);

impl InventorySlot {
    /// Returns the player inventory index of a panel cell, including its hotbar row.
    #[must_use]
    pub const fn panel_index(&self) -> Option<usize> {
        match (self.menu, self.slot) {
            (Some(_), Slot::Player(index)) => Some(index),
            _ => None,
        }
    }

    /// Returns the block-local index for an interactive cell of the opened block, such as a
    /// chest or a furnace.
    #[must_use]
    pub const fn block_index(&self) -> Option<usize> {
        match (self.menu, self.slot) {
            (Some(_), Slot::Block(index)) => Some(index),
            _ => None,
        }
    }

    /// Spawns a recessed square well with independent overlays for the key and
    /// amount; the HUD and the panel draw cells alike. Panel cells have a `menu` slot.
    pub(super) fn spawn(
        commands: &mut Commands<'_, '_>,
        slot: Slot,
        menu: Option<MenuSlot>,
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
        let wear = WearBar::spawn(commands, icon);
        let (label, index) = match slot {
            Slot::Player(index) => (
                if menu.is_some() {
                    "Inventory"
                } else {
                    "Hotbar"
                },
                index,
            ),
            Slot::Grid(index) => ("Crafting grid", index),
            Slot::Block(index) => ("Block", index),
            Slot::Result(_) => ("Crafting result", 0),
        };
        let cell = commands
            .spawn((
                Name::new(format!("{} slot {}", label, index + 1)),
                Self {
                    slot,
                    menu,
                    widgets: Widgets { icon, count, wear },
                },
                Displayed::default(),
                Node {
                    width: Val::VMin(9.),
                    height: Val::VMin(9.),
                    max_width: px(44),
                    max_height: px(44),
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::all(px(1)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                Self::face(false),
                Self::edge(false),
            ))
            .id();
        commands.entity(cell).add_child(icon);
        if matches!(slot, Slot::Player(i) if i < Inventory::HOTBAR) {
            let digit = commands
                .spawn((
                    Text::new((index + 1).to_string()),
                    TextFont::from_font_size(10.),
                    TextColor(TEXT_DIM),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(2),
                        top: px(0),
                        ..default()
                    },
                ))
                .id();
            commands.entity(cell).add_child(digit);
        }
        commands.entity(cell).add_child(count);
        cell
    }

    /// Outlines the selected hotbar slot and any left-drag targets.
    fn edge(marked: bool) -> BorderColor {
        BorderColor::all(if marked { EDGE_SELECTED } else { EDGE })
    }

    /// Face of a recessed well, brightened when hovered in a panel.
    fn face(lit: bool) -> BackgroundColor {
        BackgroundColor(if lit { FIELD_HOVER } else { FIELD })
    }

    /// Synchronizes slots when inventory or selection changes, showing what a left drag would
    /// leave in each slot it spreads into and what a crafting grid makes. Unchanged stacks do
    /// no text or image work.
    pub(crate) fn refresh(
        stores: SlotStores<'_, '_>,
        selected: Single<'_, '_, Ref<'_, HotbarSelection>, With<LocalPlayer>>,
        menu: Res<'_, InventoryMenu>,
        mut slots: Query<
            '_,
            '_,
            (
                &Self,
                &mut Displayed,
                &mut BorderColor,
                &mut BackgroundColor,
            ),
        >,
        mut content: SlotContents<'_, '_>,
    ) {
        let block = menu.block();
        let recolor = content.icons.changed();
        if !(recolor
            || stores.is_changed(block)
            || selected.is_changed()
            || menu.is_changed())
        {
            return;
        }
        let plan = menu.spread();
        for (slot, mut displayed, mut edge, mut face) in &mut slots {
            let planned = slot.menu.and_then(|cell| {
                let (_, stack) =
                    plan?.slots.iter().find(|(s, _)| *s == cell)?;
                Some(*stack)
            });
            let marked = if slot.menu.is_some() {
                planned.is_some()
            } else {
                slot.slot == Slot::Player(selected.index())
            };
            edge.set_if_neq(Self::edge(marked));
            // Panel cell faces follow the pointer; HUD slot faces follow hotbar selection.
            if slot.menu.is_none() {
                let background = if marked {
                    BackgroundColor(SURFACE_RAISED)
                } else {
                    Self::face(false)
                };
                face.set_if_neq(background);
            }
            let stack = planned.or_else(|| stores.stack(slot.slot, block));
            if !recolor && !displayed.is_added() && displayed.0 == stack {
                continue;
            }
            if recolor
                || displayed.is_added()
                || displayed.0.map(|s| s.item) != stack.map(|s| s.item)
            {
                let handle = stack.and_then(|s| content.icons.get(s.item));
                if let Ok((mut image, mut visible)) =
                    content.images.get_mut(slot.widgets.icon)
                {
                    if let Some(handle) = handle {
                        if image.image != handle {
                            image.image = handle;
                        }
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
            content.wear.show(slot.widgets.wear, stack);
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
            && slot.menu.is_some()
        {
            background.set_if_neq(Self::face(true));
        }
    }

    /// Restores the recessed background when the mouse leaves the entire cell.
    pub(crate) fn leave(
        event: On<'_, '_, PointerLeave>,
        mut cells: Query<'_, '_, (&Self, &mut BackgroundColor)>,
    ) {
        if event.pointer.id == PointerId::Mouse
            && let Ok((slot, mut background)) = cells.get_mut(event.entity)
            && slot.menu.is_some()
        {
            background.set_if_neq(Self::face(false));
        }
    }
}

/// Child components updated together from the shared inventory.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct SlotContents<'w, 's> {
    icons: SlotIcons<'w>,
    images: Query<'w, 's, (&'static mut ImageNode, &'static mut Visibility)>,
    labels: Query<'w, 's, &'static mut Text>,
    wear: WearBars<'w, 's>,
}

/// A worn stack's bar along the bottom of its icon: a dark track holding a fill as long and
/// as green as the uses left, like vanilla item bar. Hidden while the stack is unworn.
#[derive(Component)]
pub(crate) struct WearBar {
    fill: Entity,
}

impl WearBar {
    /// Vanilla track is 13 texels wide and 2 high at the bottom of a 16-texel icon; its fill
    /// is 1 texel high and rounded to whole texels.
    const TEXELS: f32 = 13.;

    /// Spawns a hidden bar inside `icon`, so it hides with the icon.
    pub(crate) fn spawn(
        commands: &mut Commands<'_, '_>,
        icon: Entity,
    ) -> Entity {
        let fill = commands
            .spawn((
                Pickable::IGNORE,
                BackgroundColor(Color::NONE),
                Node {
                    height: percent(50),
                    ..default()
                },
            ))
            .id();
        commands
            .spawn((
                Self { fill },
                Pickable::IGNORE,
                Visibility::Hidden,
                BackgroundColor(Color::BLACK),
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(12.5),
                    top: percent(81.25),
                    width: percent(81.25),
                    height: percent(12.5),
                    ..default()
                },
                ChildOf(icon),
            ))
            .add_child(fill)
            .id()
    }
}

/// Wear bars of the shown stacks, apart from the icons and cells drawing them.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct WearBars<'w, 's> {
    tracks: Query<
        'w,
        's,
        (&'static WearBar, &'static mut Visibility),
        Without<ImageNode>,
    >,
    fills: Query<
        'w,
        's,
        (&'static mut Node, &'static mut BackgroundColor),
        Without<InventorySlot>,
    >,
}

impl WearBars<'_, '_> {
    /// Sizes and colors `bar` for the uses `stack` has left, like vanilla `getBarWidth` and
    /// `getBarColor`; hides it for empty and unworn stacks.
    pub(crate) fn show(&mut self, bar: Entity, stack: Option<ItemStack>) {
        let Ok((track, mut visibility)) = self.tracks.get_mut(bar) else {
            return;
        };
        let worn = stack
            .and_then(|s| Some((s.components.damage, s.item.max_damage()?)))
            .filter(|&(damage, _)| damage > 0);
        let Some((damage, max)) = worn else {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        };
        visibility.set_if_neq(Visibility::Inherited);
        let left = 1. - f32::from(damage) / f32::from(max);
        if let Ok((mut node, mut color)) = self.fills.get_mut(track.fill) {
            node.width = percent(
                (WearBar::TEXELS * left).round() / WearBar::TEXELS * 100.,
            );
            // Hue runs from green when new to red when nearly broken.
            color.0 = Color::hsv(left * 120., 1., 1.);
        }
    }
}
