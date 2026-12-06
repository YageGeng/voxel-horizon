//! Game executable: the title screen lists the saved worlds.
//! Run `cargo run --release -p voxel-game -- --seed 42` to suggest a seed for new worlds.

use bevy::prelude::*;
use voxel_assets::{AfterLoading, GameState};
use voxel_game::{GamePlugin, LaunchOptions, SavedSettings};
use voxel_player::StarterItems;
use voxel_world::SaveRoot;

/// A stone pickaxe, axe and shovel fill the first three hotbar slots of every new world,
/// with the pickaxe's slot selected. Set here so examples and tests keep their own starting
/// inventories.
const STARTER_TOOLS: [&str; 3] = [
    "horizon:stone_pickaxe",
    "horizon:stone_axe",
    "horizon:stone_shovel",
];

/// Validates launch options before initializing the window or GPU.
fn main() -> AppExit {
    let options = match LaunchOptions::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return AppExit::error();
        }
    };
    let mut app = options.into_app(GamePlugin);
    app.add_plugins(SavedSettings).insert_resource(StarterItems(
        STARTER_TOOLS.map(str::to_owned).to_vec(),
    ));
    match SaveRoot::platform() {
        Some(root) => {
            tracing::info!("saved worlds live in {}", root.0.display());
            app.insert_resource(root)
                .insert_resource(AfterLoading(GameState::Title));
        }
        // Without a home folder nothing can be saved; play one world as before.
        None => tracing::warn!(
            "no data folder for saved worlds; this world will not be saved"
        ),
    }
    app.run()
}
