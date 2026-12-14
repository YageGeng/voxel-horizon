//! One authoritative world update per fixed simulation step. Clients interpolate
//! the sky between snapshots and never advance the server's furnaces.

use bevy::prelude::*;
use voxel_assets::Recipes;
use voxel_core::DayTime;

use crate::VoxelWorld;

impl VoxelWorld<'_, '_> {
    /// Tick the sun and loaded furnaces in the same order as a server frame.
    pub(crate) fn run_ticks(
        recipes: Option<Res<'_, Recipes>>,
        mut day: ResMut<'_, DayTime>,
        mut world: VoxelWorld<'_, '_>,
    ) {
        // Keep a frozen solar clock out of change detection. Gameplay continues.
        if day.advance {
            day.tick();
        }
        if let Some(recipes) = recipes {
            world.tick_furnaces(&recipes.0);
        }
    }
}
