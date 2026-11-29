//! Top-level application flow.

use bevy::prelude::States;

/// Whether content is still loading or the world is running.
#[derive(States, Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum GameState {
    /// Content files are loading and being assembled.
    #[default]
    Loading,
    /// Content is ready; the world runs.
    InGame,
}
