//! The selected hotbar item, shown in the avatar's right hand, and the off hand's, in its left.

use bevy::prelude::*;
use voxel_block::{DisplayHand, DisplayView};
use voxel_inventory::Item;
use voxel_scene::{ItemPose, ItemRenderer, LightFrom};

use super::{AvatarOwner, FirstPersonGrip, HandGrip};
use voxel_player::{
    Hand, HotbarSelection, Inventory, LocalPlayer, OffHandTaken, Player,
};

/// The model of an item held under a [`HandGrip`].
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldModel(pub Item);

/// The grip's presentation, current held model children and owning player.
type Grip<'a> = (
    Entity,
    &'a HandGrip,
    Has<FirstPersonGrip>,
    Option<&'a Children>,
    Option<&'a AvatarOwner>,
);

impl HeldModel {
    /// Keeps exactly one model of each hand's item under its grip, posed for that hand: the
    /// first-person arms' grips take the item's first-person pose and the body's its
    /// third-person one, mirrored for the off hand. A changed item is replaced. Runs only
    /// when the inventory, the selection or the grips change.
    pub(crate) fn follow(
        mut commands: Commands<'_, '_>,
        mut renderer: ItemRenderer<'_>,
        grips: Query<'_, '_, Grip<'_>>,
        held: Query<'_, '_, &Self>,
        local: Query<'_, '_, Entity, With<LocalPlayer>>,
        players: Query<
            '_,
            '_,
            (&Inventory, &HotbarSelection, &OffHandTaken),
            With<Player>,
        >,
    ) {
        let local = local.single().ok();
        for (grip, &HandGrip(hand), first_person, children, owner) in &grips {
            // Explicit rig grips belong to their wearer. Standalone grips use the local player.
            let player = owner.map(|owner| owner.0).or(local);
            let wanted = player
                .and_then(|player| players.get(player).ok())
                .and_then(|(inventory, selection, taken)| {
                    inventory
                        .held(hand, selection)
                        .filter(|_| !(hand == Hand::Off && taken.0))
                });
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
            let view = if first_person {
                DisplayView::FirstPerson
            } else {
                DisplayView::ThirdPerson
            };
            let display_hand = match hand {
                Hand::Main => DisplayHand::Right,
                Hand::Off => DisplayHand::Left,
            };
            let pose = visual.display.hand_pose(view, display_hand);
            let mut model = commands.spawn((
                Self(item),
                pose.pose(),
                // Shown once the item has a light sample from the cell it is in.
                Visibility::Hidden,
                ChildOf(grip),
            ));
            model.insert(visual.lit());
            // Lit by the player, not the wall or fresh block the hand reaches into.
            if let Some(player) = player {
                model.insert(LightFrom(player));
            }
        }
    }
}
