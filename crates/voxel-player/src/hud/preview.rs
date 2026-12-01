//! Read-only image of the held stack, drawn above the open inventory.
use crate::ItemStack;
use crate::menu::{InventoryMenu, InventoryPointer};
use bevy::prelude::*;
use voxel_assets::BlockIcons;

#[derive(Component)]
pub(crate) struct DragPreview {
    label: Entity,
    displayed: Option<ItemStack>,
}

type PreviewWidgets<'a> = (
    &'a mut DragPreview,
    &'a mut ImageNode,
    &'a mut UiTransform,
    &'a mut Visibility,
);

impl DragPreview {
    /// Allocates one pointer decoration for this panel's lifetime.
    pub(super) fn spawn(commands: &mut Commands<'_, '_>, panel: Entity) {
        let label = super::InventoryHud::quantity_label(commands);
        let preview = commands
            .spawn((
                Name::new("Dragged stack"),
                Self {
                    label,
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
            .id();
        commands.entity(preview).add_child(label);
    }

    /// Moves the decoration independently of layout, resolving its image and text only on stack changes.
    pub(crate) fn refresh(
        menu: Res<'_, InventoryMenu>,
        pointer: Res<'_, InventoryPointer>,
        scale: Option<Res<'_, UiScale>>,
        icons: Option<Res<'_, BlockIcons>>,
        widgets: Single<'_, '_, PreviewWidgets<'_>>,
        mut labels: Query<'_, '_, &mut Text>,
    ) {
        let (mut preview, mut image, mut transform, mut visibility) =
            widgets.into_inner();
        let Some(((_, stack), point)) = menu.dragged().zip(pointer.position)
        else {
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
            icons.as_deref().and_then(|icons| icons.get(stack.block))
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
        preview.displayed = Some(stack);
    }
}
