//! Headless app fixture shared by voxel-world integration tests.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use voxel_assets::{Blocks, GameState, WorldgenSettings};
use voxel_block::{
    BlockFile, BlockRegistry, FromRon, ModelFile, RegistryBuilder, TextureRef,
    TextureTable,
};
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_world::{StreamingAnchor, StreamingConfig, VoxelWorldPlugin};

/// Every block the worldgen config names, plus glass and water.
const NAMES: &[(&str, &str)] = &[
    ("coal_ore", "Opaque"),
    ("dirt", "Opaque"),
    ("glass", "Translucent"),
    ("grass", "Opaque"),
    ("iron_ore", "Opaque"),
    ("leaves", "Cutout"),
    ("log", "Opaque"),
    ("sand", "Opaque"),
    ("snow", "Opaque"),
    ("snowy_grass", "Opaque"),
    ("stone", "Opaque"),
];

/// Full-cube registry with one dummy texture.
pub fn registry() -> BlockRegistry {
    let blocks: BTreeMap<String, BlockFile> = NAMES
        .iter()
        .map(|(n, layer)| {
            let src = format!(
                r#"(model: "cube", textures: {{"all": "t"}}, solid: true, layer: {layer})"#
            );
            ((*n).to_owned(), BlockFile::from_ron(&src).expect("test block parses"))
        })
        .collect();
    let cube = r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {
        Up: (texture: "all", cull: true), Down: (texture: "all", cull: true),
        North: (texture: "all", cull: true), South: (texture: "all", cull: true),
        East: (texture: "all", cull: true), West: (texture: "all", cull: true)}))"#;
    let models = HashMap::from([(
        "cube".to_owned(),
        ModelFile::from_ron(cube).expect("test model parses"),
    )]);
    let textures = TextureTable(HashMap::from([(
        "t".to_owned(),
        TextureRef {
            base_layer: 0,
            frames: 1,
            frame_ms: 0,
        },
    )]));
    RegistryBuilder {
        blocks: &blocks,
        models: &models,
        textures: &textures,
    }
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
    let config = voxel_worldgen::WorldgenConfig::from_ron(include_str!(
        "../../../../assets/worldgen.ron"
    ))
    .expect("worldgen.ron parses");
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
