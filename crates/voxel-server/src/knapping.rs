//! Authoritative ownership of the offhand core and the cells chipped from it.

use crate::ServerPlayer;
use bevy::prelude::*;
use std::collections::VecDeque;
use voxel_assets::KnappingRecipes;
use voxel_inventory::{ItemStack, KnappingPattern, OFFHAND, TransferAmount};
use voxel_protocol::{ControlC2S, ControlS2C};
use voxel_world::DroppedItem;

/// A reserved core and the authoritative cut made in it.
pub struct Flake {
    core: ItemStack,
    recipe: Option<u16>,
    removed: u128,
}

impl Flake {
    /// Returns the reserved stone only while no successful strike has spent it.
    pub(crate) fn returnable_core(&self) -> Option<ItemStack> {
        (self.removed == 0).then_some(self.core)
    }

    /// Chips a present waste cell, yielding the output only when the shared outline is free.
    fn strike(
        &mut self,
        [x, y]: [u8; 2],
        recipes: &KnappingRecipes,
    ) -> Option<ItemStack> {
        let recipe = recipes.0.get(usize::from(self.recipe?))?;
        let (x, y) = (usize::from(x), usize::from(y));
        if x >= KnappingPattern::SIZE || y >= KnappingPattern::SIZE {
            return None;
        }
        let bit = 1 << (y * KnappingPattern::SIZE + x);
        if recipe.pattern.waste() & !self.removed & bit == 0 {
            return None;
        }
        self.removed |= bit;
        // Single-player discards all remaining waste when the last shared edge is cut.
        recipe
            .pattern
            .is_cut_free(self.removed)
            .then_some(recipe.result)
    }
}

impl ServerPlayer {
    /// Places a settled stack in storage and drops only the overflow at the player's feet.
    pub(crate) fn give(
        &mut self,
        stack: ItemStack,
        commands: &mut Commands<'_, '_>,
    ) {
        let rest = self.inventory.insert_within(0..OFFHAND, stack);
        if let Some(drop) = stack
            .with_count(rest)
            .and_then(|s| DroppedItem::new(s, self.motion.position, Vec3::ZERO))
        {
            drop.spawn(commands);
        }
    }

    /// Returns an untouched core to its original slot; the first chip spends it.
    pub(crate) fn cancel_knapping(&mut self, commands: &mut Commands<'_, '_>) {
        if let Some(core) = self
            .knapping
            .take()
            .and_then(|flake| flake.returnable_core())
        {
            self.return_core(core, commands);
        }
    }

    /// Restores a reserved stone to the offhand with the same overflow rule after a restart.
    pub(crate) fn return_core(
        &mut self,
        core: ItemStack,
        commands: &mut Commands<'_, '_>,
    ) {
        if self.inventory.insert_within(OFFHAND..OFFHAND + 1, core) != 0 {
            self.give(core, commands);
        }
    }

    /// Applies one ordered intent and replies with a complete baseline even on rejection.
    pub(crate) fn knap(
        &mut self,
        action: ControlC2S,
        recipes: &KnappingRecipes,
        commands: &mut Commands<'_, '_>,
        replies: &mut VecDeque<ControlS2C>,
    ) {
        match action {
            ControlC2S::StartKnapping if self.knapping.is_none() => {
                if let Some(closed) = self.close_menu(commands) {
                    replies.push_back(closed);
                }
                if let Some(main) = self.inventory.stack(self.hotbar.into())
                    && let Some(off) = self.inventory.stack(OFFHAND)
                    && main.item == off.item
                    && recipes.for_hands(main.item, off.item).next().is_some()
                    && let Some(core) =
                        self.inventory.take(OFFHAND, TransferAmount::One)
                {
                    self.mining = None;
                    self.knapping = Some(Flake {
                        core,
                        recipe: None,
                        removed: 0,
                    });
                }
                replies.push_back(self.inventory_sync());
            },
            ControlC2S::ChooseKnappingRecipe { recipe } => {
                if let Some(flake) = &mut self.knapping
                    && flake.recipe.is_none()
                    && recipes
                        .0
                        .get(usize::from(recipe))
                        .is_some_and(|r| r.ingredient.contains(flake.core.item))
                {
                    flake.recipe = Some(recipe);
                }
            },
            ControlC2S::KnapStrike { cell } => {
                if let Some(output) =
                    self.knapping.as_mut().and_then(|f| f.strike(cell, recipes))
                {
                    self.knapping = None;
                    self.give(output, commands);
                    replies.push_back(self.inventory_sync());
                }
            },
            ControlC2S::CancelKnapping => {
                self.cancel_knapping(commands);
                replies.push_back(self.inventory_sync());
            },
            _ => {},
        }
        let flake = self.knapping.as_ref();
        let recipe = flake.and_then(|f| f.recipe);
        let cells = flake.map_or(0, |f| f.removed);
        replies.push_back(ControlS2C::KnappingSync {
            active: flake.is_some(),
            material: flake.map(|f| f.core.item.id()),
            recipe,
            cells,
            remaining: recipe
                .and_then(|i| recipes.0.get(usize::from(i)))
                .map_or(0, |r| r.pattern.remaining(cells) as u16),
        });
    }
}
