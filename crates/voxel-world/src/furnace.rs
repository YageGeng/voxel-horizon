//! Furnaces burn on the game ticks, but only while their chunk is loaded, like vanilla block
//! entity ticks.

use bevy::prelude::*;
use voxel_inventory::RecipeBook;

use crate::{ReadVoxels, VoxelWorld};

impl VoxelWorld<'_, '_> {
    /// One game tick of every furnace whose block is loaded; a furnace that lit or went out
    /// switches its block's lit state, which brings its light and lit faces.
    pub(crate) fn tick_furnaces(&mut self, recipes: &RecipeBook) {
        let Some(furnaces) = self.furnaces.as_deref() else {
            return;
        };
        let loaded: Vec<(IVec3, voxel_block::BlockId)> = furnaces
            .iter()
            .filter_map(|(cell, _)| Some((cell, self.block(cell)?)))
            .filter(|&(_, id)| self.registry().is_furnace(id))
            .collect();
        let Some(furnaces) = self.furnaces.as_mut() else {
            return;
        };
        // Lit furnaces count down every tick, but the menu's cells redraw only when slots
        // change; the gauges read the counters each frame.
        let storage = furnaces.bypass_change_detection();
        let mut changed = false;
        let mut switched = Vec::new();
        for &(cell, id) in &loaded {
            let Some(furnace) = storage.at_mut(cell) else {
                continue;
            };
            let before = furnace.slots.clone();
            furnace.tick(recipes);
            changed |= furnace.slots != before;
            // Compared with the block itself, so a block saved out of step catches up too.
            if let Some(state) = self.blocks.0.furnace_lit(id, furnace.is_lit())
                && state != id
            {
                switched.push((cell, state, furnace.is_lit()));
            }
        }
        if changed {
            furnaces.set_changed();
        }
        for (cell, state, lit) in switched {
            match self.set_block(cell, state) {
                Ok(_) => tracing::debug!(
                    "furnace at {} {}",
                    cell,
                    if lit { "lit" } else { "went out" }
                ),
                Err(err) => {
                    tracing::warn!(
                        "furnace at {} cannot show its fire: {}",
                        cell,
                        err
                    );
                },
            }
        }
    }
}
