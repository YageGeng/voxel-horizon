//! Game executable.

use bevy::prelude::*;
use voxel_game::GamePlugin;

/// Runs the game.
fn main() -> AppExit {
    App::new().add_plugins(GamePlugin).run()
}
