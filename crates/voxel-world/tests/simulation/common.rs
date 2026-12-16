//! Minimal simulation fixtures shared by the world integration suites.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};

use bevy::{prelude::*, state::app::StatesPlugin};
use voxel_assets::{Blocks, ContentRules, Items, WorldgenSettings};
use voxel_block::BlockRegistry;
use voxel_core::GameState;
use voxel_inventory::Item;
use voxel_world::{
    Generator, StreamingAnchor, StreamingConfig, VoxelWorldPlugin,
};

/// Share the shipped storage and item definitions without baking a second test pack.
pub(super) fn rules() -> &'static ContentRules {
    static RULES: OnceLock<ContentRules> = OnceLock::new();
    RULES.get_or_init(|| {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        ContentRules::load_dir(&root).expect("bundled simulation rules")
    })
}

/// Stream flat terrain with the shipped blocks or a custom set of connection models.
pub(super) fn test_app(custom: Option<BlockRegistry>) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin));
    let blocks = if let Some(custom) = custom {
        Blocks(Arc::new(custom))
    } else {
        // Each furnace test owns its recipe clock. Save-only tests need no ticking recipes.
        app.insert_resource(rules().items.clone());
        rules().blocks.clone()
    };
    let settings = WorldgenSettings(
        include_str!("../../../voxel-worldgen/tests/fixtures/flat.json").into(),
    );
    let generator = Generator::from_settings(&settings, &blocks.0, None)
        .expect("flat simulation terrain");
    app.insert_resource(blocks)
        .insert_resource(generator)
        .insert_resource(
            StreamingConfig::builder()
                .radius(1)
                .unload_margin(1)
                .max_in_flight(4)
                .build(),
        )
        .insert_state(GameState::InGame);
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::default(),
        GlobalTransform::default(),
    ));
    app
}

/// Look up an inventory item in the same pack used by the simulation.
pub(super) fn item(app: &App, name: &str) -> Item {
    app.world()
        .resource::<Items>()
        .0
        .by_name(&name.parse().expect("item id"))
        .expect("bundled item")
}

/// Move the sole anchor immediately, without requiring transform propagation.
pub(super) fn move_anchor(app: &mut App, pos: Vec3) {
    let world = app.world_mut();
    let (mut local, mut global) = world
        .query_filtered::<(&mut Transform, &mut GlobalTransform), With<StreamingAnchor>>()
        .single_mut(world)
        .expect("one streaming anchor");
    local.translation = pos;
    *global = GlobalTransform::from_translation(pos);
}

/// Yield to background generation and save tasks between bounded simulation updates.
pub(super) fn run_until(
    app: &mut App,
    max: usize,
    mut done: impl FnMut(&mut App) -> bool,
) -> bool {
    for _ in 0..max {
        app.update();
        if done(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}
