//! The selected hotbar item, shown in the avatar's right hand, and the off hand's, in its left.

use bevy::prelude::*;
use voxel_inventory::Item;
use voxel_world::{ItemPose, ItemRenderer, LightFrom};

use super::{ArmsOverride, Hand, HandGrip};
use crate::{HotbarSelection, Inventory, Player};

/// The model of an item held under a [`HandGrip`].
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldModel(pub Item);

impl HeldModel {
    /// Keeps exactly one model of each hand's item under its grip, posed for that hand: the
    /// main hand's display pose, mirrored for the off hand, the same in every view since
    /// first person looks at the same hands from the avatar's eyes. A changed item is
    /// replaced. Runs only when the inventory, the selection or the grips change.
    #[expect(
        clippy::too_many_arguments,
        reason = "both hands' stacks, their grips and the player lighting them"
    )]
    pub(crate) fn follow(
        mut commands: Commands<'_, '_>,
        inventory: Res<'_, Inventory>,
        selection: Res<'_, HotbarSelection>,
        mut renderer: ItemRenderer<'_>,
        grips: Query<'_, '_, (Entity, &HandGrip, Option<&Children>)>,
        held: Query<'_, '_, &Self>,
        player: Option<Single<'_, '_, Entity, With<Player>>>,
        arms: Res<'_, ArmsOverride>,
    ) {
        for (grip, &HandGrip(hand), children) in &grips {
            // Something else, such as a flake being knapped, may take the off hand.
            let wanted = inventory
                .held(hand, &selection)
                .filter(|_| !(hand == Hand::Off && arms.hide_off_hand));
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
                Hand::Main => visual.display.hand,
                Hand::Off => visual.display.hand.mirrored(),
            };
            let mut model = commands.spawn((
                Self(item),
                pose.pose(),
                // Shown once the item has a light sample from the cell it is in.
                Visibility::Hidden,
                ChildOf(grip),
            ));
            model.insert(visual.lit());
            // Lit by the player, not the wall or fresh block the hand reaches into.
            if let Some(player) = &player {
                model.insert(LightFrom(**player));
            }
        }
    }
}
