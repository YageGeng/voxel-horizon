//! The selected hotbar item, shown under both right-hand grips.

use bevy::{light::NotShadowCaster, prelude::*};
use voxel_inventory::Item;
use voxel_world::{ItemPose, ItemRenderer};

use super::RightHandGrip;
use crate::{HotbarSelection, Inventory};

/// The model of an item held under a [`RightHandGrip`].
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldModel(pub Item);

impl HeldModel {
    /// Keeps exactly one model of the selected item under each grip, replacing it when the
    /// selected item changes and removing it for an empty or unknown slot. Runs only when the
    /// inventory, the selection or the grips change.
    pub(crate) fn follow(
        mut commands: Commands<'_, '_>,
        inventory: Res<'_, Inventory>,
        selection: Res<'_, HotbarSelection>,
        mut renderer: ItemRenderer<'_>,
        grips: Query<'_, '_, (Entity, &RightHandGrip, Option<&Children>)>,
        held: Query<'_, '_, &Self>,
    ) {
        let wanted = inventory.stack(selection.index()).map(|stack| stack.item);
        for (grip, hand, children) in &grips {
            let current = children.into_iter().flatten().find_map(|&child| {
                held.get(child).ok().map(|model| (child, model.0))
            });
            if current.map(|(_, item)| item) == wanted {
                continue;
            }
            if let Some((child, _)) = current {
                commands.entity(child).despawn();
            }
            let Some(item) = wanted else {
                continue;
            };
            let Some(visual) = renderer.visual(item) else {
                continue;
            };
            let pose = match hand {
                RightHandGrip::FirstPerson => visual.display.first_person,
                RightHandGrip::ThirdPerson => visual.display.third_person,
            };
            let mut model = commands.spawn((
                Self(item),
                pose.pose(),
                // Shown once the item has a light sample from the cell it is in.
                Visibility::Hidden,
                ChildOf(grip),
            ));
            model.insert(visual.lit());
            // The view arm is drawn close to the lens; its shadow would cover the screen.
            if *hand == RightHandGrip::FirstPerson {
                model.insert(NotShadowCaster);
            }
        }
    }
}
