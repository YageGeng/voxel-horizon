//! Pointer decorations above the open inventory: the carried stack and the hovered item's name.

use super::slot::{Displayed, SlotIcons, WearBar, WearBars};
use crate::LocalPlayer;
use crate::menu::{InventoryMenu, InventoryPanel, InventoryPointer};
use crate::{Inventory, ItemStack};
use bevy::prelude::*;
use voxel_assets::{Items, Translations};
use voxel_ui::GameSettings;
use voxel_ui::theme::popup;

/// The stack the pointer carries, drawn at the pointer.
#[derive(Component)]
pub(crate) struct CarriedPreview {
    label: Entity,
    wear: Entity,
    displayed: Option<ItemStack>,
}

type PreviewWidgets<'a> = (
    &'a mut CarriedPreview,
    &'a mut ImageNode,
    &'a mut UiTransform,
    &'a mut Visibility,
);

impl CarriedPreview {
    /// Allocates one pointer decoration for this panel's lifetime.
    pub(super) fn spawn(commands: &mut Commands<'_, '_>, panel: Entity) {
        let label = super::InventoryHud::quantity_label(commands);
        let preview = commands.spawn_empty().id();
        let wear = WearBar::spawn(commands, preview);
        commands
            .entity(preview)
            .insert((
                Name::new("Carried stack"),
                Self {
                    label,
                    wear,
                    displayed: None,
                },
                ImageNode::default(),
                Pickable::IGNORE,
                Visibility::Hidden,
                ZIndex(1),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    width: Val::VMin(7.5),
                    height: Val::VMin(7.5),
                    max_width: px(35),
                    max_height: px(35),
                    ..default()
                },
                ChildOf(panel),
            ))
            .add_child(label);
    }

    /// Moves the decoration independently of layout, resolving its image, text and wear bar
    /// only on stack changes. While a left drag spreads the stack, it shows what the split
    /// leaves carried.
    #[expect(
        clippy::too_many_arguments,
        reason = "one view per widget of the carried stack"
    )]
    pub(crate) fn refresh(
        menu: Res<'_, InventoryMenu>,
        inventory: Single<'_, '_, &Inventory, With<LocalPlayer>>,
        pointer: Res<'_, InventoryPointer>,
        scale: Option<Res<'_, UiScale>>,
        mut icons: SlotIcons<'_>,
        widgets: Single<'_, '_, PreviewWidgets<'_>>,
        mut labels: Query<'_, '_, &mut Text>,
        mut wear: WearBars<'_, '_>,
    ) {
        let (mut preview, mut image, mut transform, mut visibility) =
            widgets.into_inner();
        let carried =
            menu.spread().map_or(inventory.carried, |plan| plan.carried);
        let Some((stack, point)) = carried.zip(pointer.position) else {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        };
        // Both the icon and the cursor are relative to the full-window UI overlay.
        let point =
            point / scale.as_deref().map_or(1., |s| s.0) + Vec2::splat(4.);
        transform.set_if_neq(UiTransform::from_translation(Val2::px(
            point.x, point.y,
        )));
        visibility.set_if_neq(Visibility::Inherited);
        // Walking between columns may change the carried model without changing the stack.
        if preview.displayed == Some(stack) && !icons.changed() {
            return;
        }
        if let Some(handle) = icons.get(stack.item) {
            image.image = handle;
            image.color = Color::WHITE;
        } else {
            image.color = Color::NONE;
        }
        if let Ok(mut text) = labels.get_mut(preview.label) {
            text.set_if_neq(Text(if stack.count > 1 {
                stack.count.to_string()
            } else {
                String::new()
            }));
        }
        wear.show(preview.wear, Some(stack));
        preview.displayed = Some(stack);
    }
}

/// Translated name of the stack under the pointer.
#[derive(Component)]
pub(crate) struct ItemTooltip(Option<Named>);

/// What the tooltip text names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    /// A hovered stack's item.
    Item(voxel_inventory::Item),
    /// An empty cell's purpose, by translation key.
    Hint(&'static str),
}

impl ItemTooltip {
    /// Allocates one hidden label for this panel's lifetime.
    pub(super) fn spawn(commands: &mut Commands<'_, '_>, panel: Entity) {
        commands.spawn((
            Name::new("Item name"),
            Self(None),
            Text::default(),
            TextFont::from_font_size(15.),
            Pickable::IGNORE,
            Visibility::Hidden,
            ZIndex(2),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                padding: UiRect::axes(px(10), px(5)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            popup(),
            ChildOf(panel),
        ));
    }

    /// Names the hovered stack beside the pointer, like vanilla only with nothing carried; an
    /// empty cell with a hint, such as the off hand, names its purpose instead.
    #[expect(
        clippy::too_many_arguments,
        reason = "one read-only view per source of the name"
    )]
    pub(crate) fn refresh(
        panel: InventoryPanel<'_, '_>,
        inventory: Single<'_, '_, &Inventory, With<LocalPlayer>>,
        displayed: Query<'_, '_, &Displayed>,
        items: Option<Res<'_, Items>>,
        translations: Res<'_, Translations>,
        settings: Res<'_, GameSettings>,
        scale: Option<Res<'_, UiScale>>,
        tooltip: Single<
            '_,
            '_,
            (&mut Self, &mut Text, &mut UiTransform, &mut Visibility),
        >,
    ) {
        let (mut tooltip, mut text, mut transform, mut visibility) =
            tooltip.into_inner();
        // Invalidate while hidden as well: the pointer may return to the same item later.
        if translations.is_changed()
            || settings.is_changed()
            || items.as_ref().is_some_and(Res::is_changed)
        {
            tooltip.0 = None;
        }
        let pointed =
            panel.pointed_slot().filter(|_| inventory.carried.is_none());
        let hovered = pointed.and_then(|(cell, hint, point)| {
            // The cell already resolved its stack, including any crafting result.
            let named = match displayed.get(cell).ok()?.0 {
                Some(stack) => Named::Item(stack.item),
                None => Named::Hint(hint?),
            };
            Some((named, point))
        });
        let Some((named, point)) = hovered else {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        };
        // The text is rebuilt only when it names something else or its language changed.
        if tooltip.0 != Some(named) {
            let locale = settings.locale(&translations);
            let name = match named {
                Named::Item(item) => {
                    let Some(name) = items.as_deref().and_then(|items| {
                        translations.name_of(locale, items, item)
                    }) else {
                        visibility.set_if_neq(Visibility::Hidden);
                        return;
                    };
                    name
                },
                Named::Hint(key) => translations.text(locale, key).to_owned(),
            };
            text.0 = name;
            tooltip.0 = Some(named);
        }
        // Up and to the right of the cursor, like the dragged stack is below it.
        let point =
            point / scale.as_deref().map_or(1., |s| s.0) + Vec2::new(12., -26.);
        transform.set_if_neq(UiTransform::from_translation(Val2::px(
            point.x, point.y,
        )));
        visibility.set_if_neq(Visibility::Inherited);
    }
}
