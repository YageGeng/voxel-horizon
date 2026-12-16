//! Exercises connection propagation through model-dependent occlusion.

use crate::common;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, CollisionShape,
    Face, FromJson, ModelFile, RegistryBuilder, TagFile, TextureRef,
    TextureTable,
};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_world::{
    ChunkData, ChunkMap, EditError, Edited, EditedChunks, ReadVoxels,
    VoxelWorld,
};

/// Full cube with one dummy texture on every side.
const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t","cullface":"down"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;

/// The wall and fence straddle a chunk boundary. Only the wall can expose a full face.
struct ConnectionScene(World);

impl ConnectionScene {
    const STONE: IVec3 = IVec3::new(30, 8, 8);
    const WALL: IVec3 = IVec3::new(31, 8, 8);
    const FENCE: IVec3 = IVec3::new(32, 8, 8);

    /// Bakes the connecting models and the ordinary blocks used by streamed terrain.
    fn registry() -> BlockRegistry {
        let solid = BlockDataFile::from_json(
            r#"{"solid":true,"render_layer":"opaque"}"#,
        )
        .expect("solid block data");
        let connected = BlockDataFile::from_json(
            r#"{
            "solid":true,"render_layer":"opaque",
            "properties":{"north":["false","true"],"east":["false","true"],
                          "south":["false","true"],"west":["false","true"]},
            "behaviors":{"connects_to":"links"}
        }"#,
        )
        .expect("connecting block data");
        let post = r#"{"variants":{"":{"model":"block/post"}}}"#;
        let full = r#"{"variants":{"":{"model":"block/full"}}}"#;
        let wall = r#"{"multipart":[{"apply":{"model":"block/post"}},
            {"when":{"west":"true"},"apply":{"model":"block/full"}}]}"#;
        let inverter = r#"{"multipart":[{"apply":{"model":"block/post"}},
            {"when":{"east":"false"},"apply":{"model":"block/full"}}]}"#;
        let mut fence = connected.clone();
        fence
            .behaviors
            .as_mut()
            .expect("connection behavior")
            .collision = CollisionShape::Fence;
        let mut data = BTreeMap::new();
        let mut states = BTreeMap::new();
        // The connection fixture only needs the physical water and plant definitions.
        let water = BlockDataFile::from_json(include_str!(
            "../../../../assets/content/data/horizon/block/water.json"
        ))
        .expect("water block data");
        let plant = BlockDataFile::from_json(include_str!(
            "../../../../assets/content/data/horizon/block/tall_grass.json"
        ))
        .expect("ground cover data");
        for (name, behavior, visual) in [
            ("stone", &solid, full),
            (
                "water",
                &water,
                r#"{"variants":{"":{"model":"block/water"}}}"#,
            ),
            ("wall", &connected, wall),
            ("fence", &fence, post),
            ("inverter", &connected, inverter),
        ]
        .into_iter()
        .chain(
            [
                "poppy",
                "short_grass",
                "seed_grass",
                "tall_grass",
                "fern",
                "reed",
            ]
            .map(|name| (name, &plant, full)),
        )
        .chain(
            [
                "grass",
                "snowy_grass",
                "dirt",
                "sand",
                "gravel",
                "snow",
                "log",
                "leaves",
                "birch_log",
                "birch_leaves",
                "coal_ore",
                "iron_ore",
            ]
            .map(|name| (name, &solid, full)),
        ) {
            data.insert(name.parse().expect("block name"), behavior.clone());
            states.insert(
                name.parse().expect("block name"),
                BlockStateFile::from_json(visual).expect("blockstate"),
            );
        }
        let mut models = HashMap::from([(
            "block/water".parse().expect("water model name"),
            ModelFile::from_json(CUBE).expect("water cube"),
        )]);
        for (name, from, to) in [
            ("block/post", "6,0,6", "10,16,10"),
            ("block/full", "0,0,0", "16,16,16"),
        ] {
            let json = format!(
                r#"{{"elements":[{{"from":[{from}],"to":[{to}],"faces":{{
                "west":{{"texture":"block/t"}},"east":{{"texture":"block/t"}}
            }}}}]}}"#
            );
            models.insert(
                name.parse().expect("model name"),
                ModelFile::from_json(&json).expect("model"),
            );
        }
        let textures = TextureTable(HashMap::from([(
            "block/t".parse().expect("texture name"),
            TextureRef { base_layer: 0 },
        )]));
        let tags = BTreeMap::from([(
            "links".parse().expect("tag name"),
            TagFile::from_json(r#"{"values":[]}"#).expect("tag"),
        )]);
        RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&textures)
            .tags(&tags)
            .build()
            .build()
            .expect("registry")
    }

    /// Installs two empty chunks in the editing system.
    fn new() -> Self {
        let mut world = World::new();
        let chunks = [ChunkPos(IVec3::ZERO), ChunkPos(IVec3::X)]
            .into_iter()
            .map(|pos| {
                let entity = world
                    .spawn(ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))))
                    .id();
                (pos, entity)
            })
            .collect();
        world.insert_resource(ChunkMap(chunks));
        world.insert_resource(Blocks(Arc::new(Self::registry())));
        Self(world)
    }

    /// Resolves pack names through the same registry used by the edit transaction.
    fn id(registry: &BlockRegistry, name: &str) -> BlockId {
        registry.default_state(
            registry.block_by_name(name).expect("registered block"),
        )
    }

    /// Places blocks in the specified order using normal world edits.
    fn place<const N: usize>(&mut self, blocks: [(IVec3, &'static str); N]) {
        self.0
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                for &(cell, name) in &blocks {
                    let id = Self::id(world.registry(), name);
                    world.set_block(cell, id).expect("place block");
                }
            })
            .expect("world editor");
    }

    /// Checks the wall surface, the neighbor's connection bit and its arm collider.
    fn assert_connected(&mut self, connected: bool) {
        self.0
            .run_system_once(move |world: VoxelWorld<'_, '_>| {
                let wall = world.block(Self::WALL).expect("wall");
                let fence = world.block(Self::FENCE).expect("fence");
                let registry = world.registry();
                let expected = if connected { "true" } else { "false" };
                assert_eq!(registry.property(wall, "west"), Some(expected));
                assert_eq!(
                    registry.state(wall).occludes.get(Face::East.index()),
                    Some(&connected)
                );
                assert_eq!(registry.property(fence, "west"), Some(expected));
                assert_eq!(
                    registry
                        .state(fence)
                        .collision
                        .iter()
                        .any(|b| b.min.x == 0.),
                    connected
                );
            })
            .expect("world reader");
    }
}

/// Adding the support last must grow the arm two cells away across the chunk boundary.
#[test]
fn support_placed_last_connects_the_outer_fence() {
    use ConnectionScene as S;
    let mut scene = S::new();
    scene.place([(S::WALL, "wall"), (S::FENCE, "fence")]);
    scene.assert_connected(false);
    scene.place([(S::STONE, "stone")]);
    scene.assert_connected(true);
}

/// Building outward from the support yields the same shape, and breaking it removes the arm.
#[test]
fn support_placed_first_and_then_removed_refreshes_the_outer_fence() {
    use ConnectionScene as S;
    let mut scene = S::new();
    scene.place([(S::STONE, "stone"), (S::WALL, "wall"), (S::FENCE, "fence")]);
    scene.assert_connected(true);
    scene
        .0
        .run_system_once(|mut world: VoxelWorld<'_, '_>| {
            world
                .set_block(S::STONE, BlockId::AIR)
                .expect("break support");
        })
        .expect("world editor");
    scene.assert_connected(false);
}

/// An obstruction at the final arm must roll back the support and the intermediate wall.
#[test]
fn obstruction_two_cells_away_rejects_the_entire_placement() {
    use ConnectionScene as S;
    let mut scene = S::new();
    scene.place([(S::WALL, "wall"), (S::FENCE, "fence")]);
    scene
        .0
        .run_system_once(|mut world: VoxelWorld<'_, '_>| {
            let stone = S::id(world.registry(), "stone");
            assert_eq!(
                world.set_block_if(S::STONE, stone, |cell, state| {
                    cell != S::FENCE
                        || state.collision.iter().all(|b| b.min.x > 0.)
                }),
                Err(EditError::Obstructed(S::FENCE))
            );
            assert_eq!(world.block(S::STONE), Some(BlockId::AIR));
        })
        .expect("world editor");
    scene.assert_connected(false);
}

/// A circular dependency with no stable state must return control without committing either cell.
#[test]
fn inconsistent_occlusion_cycle_rejects_the_edit() {
    use ConnectionScene as S;
    let mut scene = S::new();
    scene.place([(S::STONE, "inverter")]);
    scene
        .0
        .run_system_once(|mut world: VoxelWorld<'_, '_>| {
            let wall = S::id(world.registry(), "wall");
            let before = world.block(S::STONE);
            assert!(matches!(
                world.set_block(S::WALL, wall),
                Err(EditError::UnstableConnections(_))
            ));
            assert_eq!(world.block(S::WALL), Some(BlockId::AIR));
            assert_eq!(world.block(S::STONE), before);
        })
        .expect("world editor");
}

/// Independent connections still settle when the same pair of restored chunks contains a cycle.
#[test]
fn restoring_an_oscillating_boundary_preserves_an_independent_chain() {
    use ConnectionScene as S;
    let registry = S::registry();
    let support = S::WALL;
    let wall = support + IVec3::X;
    let fence = wall + IVec3::X;
    let inverter = support + 8 * IVec3::Z;
    let cycle_wall = inverter + IVec3::X;
    let mut cached = EditedChunks::default();
    for (cell, name) in [
        (support, "stone"),
        (wall, "wall"),
        (fence, "fence"),
        (inverter, "inverter"),
        (cycle_wall, "wall"),
    ] {
        let (pos, local) = ChunkPos::from_world(cell);
        let chunk = cached
            .0
            .entry(pos)
            .or_insert_with(|| Arc::new(Chunk::Uniform(BlockId::AIR)));
        Arc::make_mut(chunk).set(local, S::id(&registry, name));
    }
    let mut app = common::test_app(Some(registry));
    app.insert_resource(cached);
    // Center on the eastern chunk so the western cache entry is first among its neighbors.
    common::move_anchor(&mut app, wall.as_vec3());
    assert!(
        common::run_until(&mut app, 1, |app| {
            app.world_mut().query::<&Edited>().iter(app.world()).count() == 2
        }),
        "both cached chunks must return on the same frame"
    );
    app.world_mut()
        .run_system_once(move |world: VoxelWorld<'_, '_>| {
            let property = |cell, name| {
                world
                    .registry()
                    .property(world.block(cell).expect("restored cell"), name)
            };
            assert_eq!(property(wall, "west"), Some("true"), "supported wall");
            assert_eq!(
                property(fence, "west"),
                Some("true"),
                "second-hop fence"
            );
            assert_eq!(
                property(inverter, "east"),
                Some("false"),
                "restored inverter"
            );
            assert_eq!(
                property(cycle_wall, "west"),
                Some("false"),
                "restored cycle wall"
            );
        })
        .expect("world reader");
}

/// Opposite extremes of the horizontal coordinate range have no shared neighbor.
#[test]
fn edits_at_horizontal_limits_do_not_wrap_connections() {
    let mut scene = ConnectionScene::new();
    let extremes = [
        (IVec3::new(i32::MIN, 8, 0), "west"),
        (IVec3::new(i32::MAX, 8, 0), "east"),
        (IVec3::new(0, 8, i32::MIN), "north"),
        (IVec3::new(0, 8, i32::MAX), "south"),
    ];
    for (cell, _) in extremes {
        let (pos, _) = ChunkPos::from_world(cell);
        let entity = scene
            .0
            .spawn(ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))))
            .id();
        scene.0.resource_mut::<ChunkMap>().0.insert(pos, entity);
    }
    scene.place(extremes.map(|(cell, _)| (cell, "fence")));
    scene
        .0
        .run_system_once(move |world: VoxelWorld<'_, '_>| {
            for (cell, side) in extremes {
                let id = world.block(cell).expect("loaded boundary cell");
                assert_eq!(
                    world.registry().property(id, side),
                    Some("false"),
                    "{cell}"
                );
            }
        })
        .expect("world reader");
}
