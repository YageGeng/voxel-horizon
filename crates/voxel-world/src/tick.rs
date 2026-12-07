//! Vanilla game ticks, 20 a second, counted from the fixed timestep. Each advances the time of
//! day and then burns the furnaces whose chunk is loaded, in the order of vanilla
//! `ServerLevel.tick`.

use std::time::Duration;

use bevy::prelude::*;
use voxel_assets::Recipes;
use voxel_render::DayTime;

use crate::VoxelWorld;

impl VoxelWorld<'_, '_> {
    /// One vanilla game tick.
    const TICK: Duration = Duration::from_millis(50);

    /// Runs the game ticks this fixed step completes, carrying the remainder in `clock`.
    pub(crate) fn run_ticks(
        time: Res<'_, Time>,
        mut clock: Local<'_, Duration>,
        recipes: Option<Res<'_, Recipes>>,
        mut day: Option<ResMut<'_, DayTime>>,
        mut world: VoxelWorld<'_, '_>,
    ) {
        *clock += time.delta();
        while *clock >= Self::TICK {
            *clock -= Self::TICK;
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
