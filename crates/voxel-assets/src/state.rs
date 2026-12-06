//! Top-level application flow.

use bevy::prelude::{Resource, States};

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
