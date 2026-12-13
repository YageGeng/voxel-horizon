//! Runtime state shared by the game, world and renderer.

use bevy::prelude::{Resource, States};
#[cfg(feature = "client")]
use bevy::render::extract_resource::ExtractResource;

pub use voxel_core::PlayerId;

/// Whether content is still loading, the title screen is up, or a world is running.
#[derive(States, Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum GameState {
    /// Content files are loading and being assembled.
    #[default]
    Loading,
    /// Content is ready; the world runs.
    InGame,
    /// The title screen, where saved worlds are chosen, created and deleted.
    Title,
}

/// The state entered once content has loaded. Without it the world starts at once, as in
/// examples and tests; the game executable goes to the title screen instead.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Resource)]
pub struct AfterLoading(pub GameState);

/// Optional seed that overrides the content pack setting when compiling terrain.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Resource)]
pub struct WorldSeed(pub i32);

/// The time of day in game ticks, like vanilla `DayTime`: 24000 a day, counted from the
/// world's first sunrise.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "client", derive(ExtractResource))]
#[cfg_attr(feature = "client", extract_app(bevy::render::RenderApp))]
pub struct DayTime {
    /// Game ticks since the world's first sunrise.
    pub ticks: u64,
    /// Whether game ticks advance the clock, like vanilla `advance_time` game rule.
    pub advance: bool,
}

impl Default for DayTime {
    /// A new world's first sunrise, with the clock running.
    fn default() -> Self {
        Self {
            ticks: 0,
            advance: true,
        }
    }
}

impl DayTime {
    /// Shared step for simulation ticks and client-side solar motion.
    pub const TICK: std::time::Duration = std::time::Duration::from_millis(50);
    /// Game ticks in a day.
    pub const DAY: u64 = 24_000;
    /// The tick whose sun the scenery was tuned under; examples stop the clock here so
    /// their shots stay comparable.
    pub const TUNED: u64 = 4091;

    /// Advances one game tick, unless the clock is stopped.
    pub fn tick(&mut self) {
        if self.advance {
            self.ticks += 1;
        }
    }
}
