//! Game executable.
//! Run `cargo run --release -p voxel-game -- --seed 42` to choose a world.

use bevy::prelude::*;
use voxel_assets::{GameState, Items};
use voxel_game::{GamePlugin, LaunchOptions, SavedSettings};
use voxel_player::Inventory;

/// Validates launch options before initializing the window or GPU.
fn main() -> AppExit {
    let options = match LaunchOptions::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return AppExit::error();
        }
    };
    options
        .into_app(GamePlugin)
        .add_plugins(SavedSettings)
        .add_systems(OnEnter(GameState::InGame), hand_starter_tools)
        .run()
}

/// Puts a stone pickaxe, axe and shovel in the first three hotbar slots of every new world,
/// with the pickaxe's slot selected. Lives in the executable so examples and tests keep
/// their own starting inventories.
fn hand_starter_tools(
    items: Res<'_, Items>,
    mut inventory: ResMut<'_, Inventory>,
) {
    const TOOLS: [&str; 3] = [
        "horizon:stone_pickaxe",
        "horizon:stone_axe",
        "horizon:stone_shovel",
    ];
    for name in TOOLS {
        let Some(item) = name.parse().ok().and_then(|id| items.0.by_name(&id))
        else {
            tracing::warn!("content pack has no {}, starting without it", name);
            continue;
        };
        if inventory.collect_one(item) {
            tracing::info!("starting the world holding {}", name);
        }
    }
}
