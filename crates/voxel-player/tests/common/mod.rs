//! Headless player fixture: a stone floor below y=0 and air above.
#![allow(dead_code, reason = "each test binary uses a subset of the helpers")]

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bevy::input::InputPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use voxel_assets::{Blocks, GameState, Hotbar, WorldgenSettings};
use voxel_block::{
    BlockFile, BlockId, BlockRegistry, FromRon, ModelFile, RegistryBuilder,
    TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_player::{PhysicsPos, Player, VoxelPlayerPlugin};
use voxel_world::{ChunkCoord, ChunkData, ChunkEntity, ChunkMap, Generator};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig, WorldgenIds};

const NAMES: &[&str] = &[
    "coal_ore",
    "dirt",
    "grass",
    "iron_ore",
    "leaves",
    "sand",
    "snow",
    "snowy_grass",
    "stone",
];

const CUBE: &str = r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {
    Up: (texture: "all", cull: true), Down: (texture: "all", cull: true),
    North: (texture: "all", cull: true), South: (texture: "all", cull: true),
    East: (texture: "all", cull: true), West: (texture: "all", cull: true)}))"#;

const LOG: &str = r#"(properties: {"axis": ["y", "x", "z"]},
    variants: [(when: {"axis": "y"}, model: "cube"),
               (when: {"axis": "x"}, model: "cube", rotate_x: 90, rotate_y: 90),
               (when: {"axis": "z"}, model: "cube", rotate_x: 90)],
    textures: {"all": "t"}, solid: true, layer: Opaque)"#;

/// Full-cube registry plus an axis-rotatable log.
pub fn registry() -> BlockRegistry {
    let mut blocks: BTreeMap<String, BlockFile> = NAMES
        .iter()
        .map(|n| {
            let src = r#"(model: "cube", textures: {"all": "t"}, solid: true, layer: Opaque)"#;
            ((*n).to_owned(), BlockFile::from_ron(src).expect("block parses"))
        })
        .collect();
    blocks.insert(
        "log".to_owned(),
        BlockFile::from_ron(LOG).expect("log parses"),
    );
    let models = HashMap::from([(
        "cube".to_owned(),
        ModelFile::from_ron(CUBE).expect("model parses"),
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
    .expect("registry builds")
}

/// State id of `name`.
pub fn id(app: &App, name: &str) -> BlockId {
    let r = &app.world().resource::<Blocks>().0;
    r.default_state(r.block_by_name(name).expect("known block"))
}

/// Headless app with the player plugin; `with_floor` loads chunk
/// (0,-1,0) as stone and (0,0,0) as air.
pub fn player_app(with_floor: bool) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        InputPlugin,
        AssetPlugin::default(),
        bevy::transform::TransformPlugin,
    ));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1.0 / 64.0),
    ));
    let registry = Arc::new(registry());
    let config: WorldgenConfig = WorldgenConfig::from_ron(include_str!(
        "../../../../assets/worldgen.ron"
    ))
    .expect("worldgen parses");
    let ids = WorldgenIds::resolve(&config.blocks, &config.ores, &registry)
        .expect("ids resolve");
    let config = Arc::new(config);
    app.insert_resource(Generator(Arc::new(TerrainGenerator::new(
        Arc::clone(&config),
        ids,
    ))));
    app.insert_resource(WorldgenSettings(config));
    let log = registry.block_by_name("log").expect("log block");
    app.insert_resource(Hotbar(vec![log]));
    app.insert_resource(Blocks(Arc::clone(&registry)));
    app.init_resource::<ChunkMap>();
    app.add_plugins(VoxelPlayerPlugin);
    app.insert_state(GameState::InGame);
    if with_floor {
        let stone = registry
            .default_state(registry.block_by_name("stone").expect("stone"));
        for (pos, chunk) in [
            (IVec3::NEG_Y, Chunk::Uniform(stone)),
            (IVec3::ZERO, Chunk::Uniform(BlockId::AIR)),
        ] {
            let e = app
                .world_mut()
                .spawn((
                    ChunkEntity,
                    ChunkCoord(ChunkPos(pos)),
                    ChunkData(Arc::new(chunk)),
                ))
                .id();
            app.world_mut()
                .resource_mut::<ChunkMap>()
                .0
                .insert(ChunkPos(pos), e);
        }
    }
    app.update();
    app
}

/// Teleports the player's feet to `pos`.
pub fn place_player(app: &mut App, pos: Vec3) {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&mut PhysicsPos, With<Player>>();
    for mut p in q.iter_mut(world) {
        p.prev = pos;
        p.curr = pos;
    }
}

/// Current feet position.
pub fn feet(app: &mut App) -> Vec3 {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&PhysicsPos, With<Player>>();
    q.iter(world).next().expect("player exists").curr
}
