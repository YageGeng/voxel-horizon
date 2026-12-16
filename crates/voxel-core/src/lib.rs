//! Engine-independent identifiers and simulation data, with optional Bevy runtime resources.

// Wildlife is shared by the headless rules, wire format and client.
mod animal;
pub use animal::{AnimalAction, AnimalKind};
mod location;
mod player_id;
mod weather;
pub use weather::{
    Lightning, Weather, WeatherCell, WeatherCode, WeatherGrid, WeatherKey,
    WeatherKind,
};
#[cfg(feature = "runtime")]
mod state;

#[cfg(feature = "runtime")]
pub use state::{AfterLoading, DayTime, GameState, WorldSeed};

pub use location::{LocationError, ResourceLocation};
pub use player_id::{PlayerId, PlayerIdError};

/// One authoritative update and one prediction step share the same tick rate.
pub const TICKS_PER_SECOND: u32 = 30;

/// The terrain sampler and the runtime both use a thirty-minute solar day.
pub const TICKS_PER_DAY: u64 = 30 * 60 * TICKS_PER_SECOND as u64;

/// Convert absolute simulation ticks, including fractional render ticks, to
/// solar seconds. Keeping completed days prevents weather resets at midnight.
pub fn solar_seconds(ticks: f64) -> f64 {
    ticks * (86_400. / TICKS_PER_DAY as f64)
}
