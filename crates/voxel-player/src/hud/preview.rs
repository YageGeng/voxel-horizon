//! Pointer decorations above the open inventory: the carried stack and the hovered item's name.
use super::slot::{WearBar, WearBars};
use crate::menu::{InventoryMenu, InventoryPanel, InventoryPointer};
use crate::theme::popup;
use crate::{GameSettings, Inventory, ItemStack};
use bevy::prelude::*;
use voxel_assets::{ItemIcons, Items, Translations};
use voxel_world::Chests;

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
        inventory: Res<'_, Inventory>,
        pointer: Res<'_, InventoryPointer>,
        scale: Option<Res<'_, UiScale>>,
        icons: Option<Res<'_, ItemIcons>>,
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
        if preview.displayed == Some(stack) {
            return;
        }
        if let Some(handle) =
            icons.as_deref().and_then(|icons| icons.get(stack.item))
        {
            image.image = handle.clone();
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
pub(crate) struct ItemTooltip;

impl ItemTooltip {
    /// Allocates one hidden label for this panel's lifetime.
    pub(super) fn spawn(commands: &mut Commands<'_, '_>, panel: Entity) {
        commands.spawn((
            Name::new("Item name"),
            Self,
            Text::default(),
            TextFont::from_font_size(15.),
            Pickable::IGNORE,
            Visibility::Hidden,
            ZIndex(2),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                padding: UiRect::axes(px(8), px(4)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            popup(),
            ChildOf(panel),
        ));
    }

    /// Names the hovered stack beside the pointer, like Java only with nothing carried.
    #[expect(
        clippy::too_many_arguments,
        reason = "one read-only view per source of the name"
    )]
    pub(crate) fn refresh(
        panel: InventoryPanel<'_, '_>,
        inventory: Res<'_, Inventory>,
        chests: Res<'_, Chests>,
        items: Option<Res<'_, Items>>,
        translations: Res<'_, Translations>,
        settings: Res<'_, GameSettings>,
        scale: Option<Res<'_, UiScale>>,
        tooltip: Single<
            '_,
            '_,
            (&mut Text, &mut UiTransform, &mut Visibility),
            With<Self>,
        >,
    ) {
        let (mut text, mut transform, mut visibility) = tooltip.into_inner();
        let chest = panel.chest().and_then(|id| chests.get(id));
        let pointed =
            panel.pointed_slot().filter(|_| inventory.carried.is_none());
        let hovered = pointed.and_then(|(slot, point)| {
            let stack = slot.stack(&inventory, chest)?;
            Some((items.as_deref()?.0.get(stack.item)?, point))
        });
        let Some((def, point)) = hovered else {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        };
        let name = translations.item_name(settings.locale(&translations), def);
        if text.0 != name {
            text.0 = name;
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
