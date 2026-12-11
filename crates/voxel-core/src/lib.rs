//! Shared content and player identifiers for voxel crates.

mod location;
mod player_id;

pub use location::{LocationError, ResourceLocation};
pub use player_id::{PlayerId, PlayerIdError};
