//! The light of light sources in the player's hands, published for the voxel shaders.

use bevy::prelude::*;
use voxel_assets::{Blocks, Items};
use voxel_block::BlockRegistry;
use voxel_inventory::Item;
use voxel_render::{HandLight, HeldLight};

use crate::{HotbarSelection, Inventory, LocalPlayer, Player};

impl Inventory {
    /// Blocks below the eyes the held light starts from, like Complementary's held light.
    const HELD_LIGHT_DROP: f32 = 0.7;

    /// Writes what the hands hold into [`HeldLight`], from the player's chest height in
    /// every view, never from a camera behind the player. Runs after transforms propagate,
    /// so the light starts where the player is drawn this frame.
    pub(crate) fn publish_held_light(
        items: Res<'_, Items>,
        blocks: Res<'_, Blocks>,
        player: Single<
            '_,
            '_,
            (&Self, &HotbarSelection, &GlobalTransform),
            With<LocalPlayer>,
        >,
        mut light: ResMut<'_, HeldLight>,
    ) {
        // A placeable light source lights with its block's default state; anything else
        // gives no light.
        let hand = |item: Option<Item>| {
            let registry: &BlockRegistry = &blocks.0;
            item.and_then(|item| items.0.get(item)?.block)
                .map(|block| registry.default_state(block))
                .map_or_else(HandLight::default, |state| HandLight {
                    level: f32::from(registry.emissions().level(state)),
                    color: registry.light_color(state),
                })
        };
        let (inventory, selection, transform) = *player;
        let (main, off) = inventory.hands(selection);
        let (main, off) = (hand(main), hand(off));
        // Hands without light leave the buffer alone however the player moves.
        let held = if main.level > 0. || off.level > 0. {
            HeldLight {
                origin: transform.translation()
                    + Vec3::Y * (Player::EYE_HEIGHT - Self::HELD_LIGHT_DROP),
                main,
                off,
            }
        } else {
            HeldLight::default()
        };
        light.set_if_neq(held);
    }
}
