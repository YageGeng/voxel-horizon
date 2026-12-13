//! Vanilla game ticks, 20 a second, counted from the fixed timestep. Each advances the time of
//! day and then burns the furnaces whose chunk is loaded, in the order of vanilla
//! `ServerLevel.tick`.

use std::time::Duration;

use bevy::prelude::*;
use voxel_assets::Recipes;
use voxel_state::DayTime;

use crate::VoxelWorld;

impl VoxelWorld<'_, '_> {
    /// Runs the game ticks this fixed step completes, carrying the remainder in `clock`.
    pub(crate) fn run_ticks(
        time: Res<'_, Time>,
        mut clock: Local<'_, Duration>,
        recipes: Option<Res<'_, Recipes>>,
        mut day: Option<ResMut<'_, DayTime>>,
        mut world: VoxelWorld<'_, '_>,
    ) {
        *clock += time.delta();
        // Use the same tick duration as the client sky between clock samples.
        while *clock >= DayTime::TICK {
            *clock -= DayTime::TICK;
            // Reading `advance` first leaves a stopped clock unchanged for change detection.
            if let Some(day) = day.as_mut().filter(|day| day.advance) {
                day.tick();
            }
            if let Some(recipes) = &recipes {
                world.tick_furnaces(&recipes.0);
            }
        }
    }
}
