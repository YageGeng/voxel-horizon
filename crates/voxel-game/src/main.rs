//! Game executable.
//! Run `cargo run --release -p voxel-game -- --seed 42` to choose a world.

use bevy::prelude::*;
use voxel_game::{GamePlugin, LaunchOptions};

/// Validates launch options before initializing the window or GPU.
fn main() -> AppExit {
    let options = match LaunchOptions::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return AppExit::error();
        }
    };
    options.into_app(GamePlugin).run()
}
