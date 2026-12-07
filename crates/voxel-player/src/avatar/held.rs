//! The selected hotbar item, shown in the avatar's right hand.

use bevy::prelude::*;
use voxel_inventory::Item;
use voxel_world::{ItemPose, ItemRenderer};

use super::RightHandGrip;
use crate::{HotbarSelection, Inventory};

/// The model of an item held under a [`RightHandGrip`].
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldModel(pub Item);

impl HeldModel {
    /// Keeps exactly one model of the selected item under each grip, posed for the avatar's
    /// hand: the same pose in every view, since first person looks at the same hand from the
    /// avatar's eyes. A changed item is replaced. Runs only when the inventory, the selection
    /// or the grips change.
    pub(crate) fn follow(
        mut commands: Commands<'_, '_>,
        inventory: Res<'_, Inventory>,
        selection: Res<'_, HotbarSelection>,
        mut renderer: ItemRenderer<'_>,
        grips: Query<'_, '_, (Entity, Option<&Children>), With<RightHandGrip>>,
        held: Query<'_, '_, &Self>,
    ) {
        let wanted = inventory.selected(&selection);
        for (grip, children) in &grips {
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
            let mut model = commands.spawn((
                Self(item),
                visual.display.hand.pose(),
                // Shown once the item has a light sample from the cell it is in.
                Visibility::Hidden,
                ChildOf(grip),
            ));
            model.insert(visual.lit());
        }
    }
}
