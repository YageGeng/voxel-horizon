//! Game executable.

use bevy::prelude::*;
use voxel_game::GamePlugin;
use voxel_world::{FaceCulling, TerrainOrder};

/// Runs the game. Optional overrides select native batching or directional terrain draws.
fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins(GamePlugin);
    for arg in std::env::args_os().skip(1) {
        if arg == "--face-culling" {
            app.insert_resource(TerrainOrder::Near)
                .insert_resource(FaceCulling::Enabled);
        } else if arg == "--native-terrain" {
            app.insert_resource(TerrainOrder::Native)
                .insert_resource(FaceCulling::Disabled);
        }
    }
    app.run()
}
