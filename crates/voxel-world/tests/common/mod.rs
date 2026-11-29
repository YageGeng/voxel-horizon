//! Headless app fixture shared by voxel-world integration tests.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use voxel_assets::{Blocks, GameState, WorldgenSettings};
use voxel_block::{
    BlockDataFile, BlockRegistry, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_world::{StreamingAnchor, StreamingConfig, VoxelWorldPlugin};

/// Every block the worldgen config names, plus glass and water.
const NAMES: &[(&str, &str)] = &[
    ("coal_ore", "opaque"),
    ("dirt", "opaque"),
    ("glass", "translucent"),
    ("grass", "opaque"),
    ("iron_ore", "opaque"),
    ("leaves", "cutout"),
    ("log", "opaque"),
    ("sand", "opaque"),
    ("snow", "opaque"),
    ("snowy_grass", "opaque"),
    ("stone", "opaque"),
];

/// Full cube with one dummy texture on every side.
const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t","cullface":"down"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;

/// Full-cube registry with one dummy texture.
pub fn registry() -> BlockRegistry {
    let id = |s: &str| s.parse::<ResourceLocation>().expect("test id");
    let states: BTreeMap<_, _> = NAMES
        .iter()
        .map(|(n, _)| {
            let src = r#"{"variants":{"":{"model":"block/cube"}}}"#;
            (
                id(n),
                BlockStateFile::from_json(src).expect("test state parses"),
            )
        })
        .collect();
    let data: BTreeMap<_, _> = NAMES
        .iter()
        .map(|(n, layer)| {
            let src = format!(r#"{{"solid":true,"render_layer":"{layer}"}}"#);
            (
                id(n),
                BlockDataFile::from_json(&src).expect("test data parses"),
            )
        })
        .collect();
    let models = HashMap::from([(
        id("block/cube"),
        ModelFile::from_json(CUBE).expect("test model parses"),
    )]);
    let textures = TextureTable(HashMap::from([(
        id("block/t"),
        TextureRef { base_layer: 0 },
    )]));
    RegistryBuilder::builder()
        .states(&states)
        .data(&data)
        .models(&models)
        .textures(&textures)
        .tags(&BTreeMap::new())
        .build()
        .build()
        .expect("test setup")
}

/// A headless in-game app streaming around an anchor at the origin.
pub fn test_app(radius: i32) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, AssetPlugin::default()));
    app.init_asset::<Mesh>().init_asset::<VoxelMaterial>();
    app.insert_resource(VoxelMaterials {
        solid: Handle::default(),
        translucent: Handle::default(),
    });
    app.insert_resource(Blocks(Arc::new(registry())));
    let config = voxel_worldgen::WorldgenConfig::from_json(include_str!(
        "../../../../assets/content/data/horizon/worldgen/settings.json"
    ))
    .expect("worldgen settings parse");
    app.insert_resource(WorldgenSettings(Arc::new(config)));
    app.insert_resource(
        StreamingConfig::builder()
            .radius(radius)
            .unload_margin(1)
            .max_in_flight(4)
            .mesh_swaps_per_frame(64)
            .build(),
    );
    app.add_plugins(VoxelWorldPlugin);
    app.insert_state(GameState::InGame);
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::default(),
        GlobalTransform::default(),
    ));
    app
}

/// Moves the anchor to `pos`.
pub fn move_anchor(app: &mut App, pos: Vec3) {
    let world = app.world_mut();
    let mut q = world.query_filtered::<(&mut Transform, &mut GlobalTransform), With<StreamingAnchor>>();
    for (mut t, mut g) in q.iter_mut(world) {
        t.translation = pos;
        *g = GlobalTransform::from_translation(pos);
    }
}

/// Updates until `done` holds or `max` updates pass; returns whether it held.
pub fn run_until(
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
