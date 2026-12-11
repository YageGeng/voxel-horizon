//! Game executable: the title screen lists the saved worlds.
//! Run `cargo run --release -p voxel-game -- --seed 42` to suggest a seed for new worlds.

use bevy::prelude::*;
use voxel_avatar::AvatarLibrary;
use voxel_game::{GamePlugin, LaunchOptions, SavedSettings};
use voxel_world::SaveRoot;

/// Validates launch options before initializing the window or GPU.
fn main() -> AppExit {
    // Let clap print help and return its standard exit code before starting Bevy.
    let options = <LaunchOptions as clap::Parser>::parse();
    let mut app = options
        .into_survival_app((GamePlugin, SavedSettings), SaveRoot::platform());
    // Player models are installed in the data folder, beside the saved worlds.
    app.insert_resource(AvatarLibrary::new(SaveRoot::models_dir()));
    app.run()
}
