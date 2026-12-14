//! Runtime state shared by the game, world and renderer.

use bevy::prelude::{Resource, States};
#[cfg(feature = "client")]
use bevy::render::extract_resource::ExtractResource;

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

/// Simulation ticks since day zero at midnight. The solar clock may be frozen
/// independently of player motion, transport and other world simulation.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "client", derive(ExtractResource))]
#[cfg_attr(feature = "client", extract_app(bevy::render::RenderApp))]
pub struct DayTime {
    /// Absolute solar tick count, including completed days.
    pub ticks: u64,
    /// Whether to advance the sun and the atmospheric simulation.
    pub advance: bool,
}

impl Default for DayTime {
    /// Start new worlds in the morning with the clock running.
    fn default() -> Self {
        Self {
            ticks: Self::START,
            advance: true,
        }
    }
}

impl DayTime {
    /// Authoritative simulation and input samples per second.
    pub const TPS: u32 = crate::TICKS_PER_SECOND;
    /// One shared Bevy fixed step. Logical time uses tick counts to avoid accumulating rounding.
    pub const TICK: std::time::Duration =
        std::time::Duration::from_nanos(1_000_000_000 / Self::TPS as u64);
    /// Thirty real minutes per solar cycle, or 48 world seconds per real second.
    pub const DAY: u64 = crate::TICKS_PER_DAY;
    /// A game hour lasts 75 real seconds.
    pub const HOUR: u64 = Self::DAY / 24;
    /// New worlds begin at 09:00.
    pub const START: u64 = 9 * Self::HOUR;
    /// Stable late-morning light for examples and fixed camera tests.
    pub const TUNED: u64 = 10 * Self::HOUR;

    /// Override Bevy's initial fixed frequency even when its time plugin was added first.
    pub fn configure(app: &mut bevy::prelude::App) {
        app.world_mut()
            .get_resource_or_init::<bevy::prelude::Time<bevy::prelude::Fixed>>()
            .set_timestep(Self::TICK);
    }

    /// Absolute world time in solar seconds for weather and other continuous systems.
    pub fn seconds(self) -> f64 {
        crate::solar_seconds(self.ticks as f64)
    }

    /// Advance one simulation tick unless the sky is paused.
    pub fn tick(&mut self) {
        if self.advance {
            self.ticks = self.ticks.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Civil time and the fixed-step runner count exactly the same number of ticks.
    #[test]
    fn solar_cycle_is_thirty_minutes_from_nine_am() {
        let mut clock = DayTime::default();
        assert_eq!(clock.seconds(), 9. * 3_600.);
        for _ in 0..30 * 60 * DayTime::TPS {
            clock.tick();
        }
        assert_eq!(clock.ticks % DayTime::DAY, DayTime::START);
        assert_eq!(clock.seconds(), 33. * 3_600.);
        clock.advance = false;
        clock.tick();
        assert_eq!(clock.ticks, DayTime::DAY + DayTime::START);
    }
}
