//! Headless app fixture shared by voxel-scene integration tests.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use voxel_assets::{Blocks, ItemRegistry, Items};
use voxel_block::{
    BlockDataFile, BlockRegistry, BlockStateFile, FromJson, ItemDataFile,
    ItemDisplay, ItemModel, ModelFile, RegistryBuilder, ResourceLocation,
    TextureRef, TextureTable,
};
use voxel_inventory::Item;
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_scene::VoxelScenePlugin;
use voxel_state::GameState;
use voxel_world::{Generator, StreamingAnchor, StreamingConfig};

/// The same non-solid, self-culling water used by the terrain generator.
pub const WATER_DATA: &str =
    include_str!("../../../../assets/content/data/horizon/block/water.json");

/// Non-solid plants named by the built-in terrain rules.
pub const PLANTS: &[&str] = &[
    "poppy",
    "short_grass",
    "seed_grass",
    "tall_grass",
    "fern",
    "reed",
];

/// Terrain materials plus glass for edit tests.
const NAMES: &[(&str, &str)] = &[
    ("birch_leaves", "cutout"),
    ("birch_log", "opaque"),
    ("coal_ore", "opaque"),
    ("dirt", "opaque"),
    ("glass", "translucent"),
    ("grass", "opaque"),
    ("gravel", "opaque"),
    ("iron_ore", "opaque"),
    ("lamp", "opaque"),
    ("leaves", "cutout"),
    ("log", "opaque"),
    ("sand", "opaque"),
    ("slab", "opaque"),
    ("snow", "opaque"),
    ("snowy_grass", "opaque"),
    ("stone", "opaque"),
    ("water", "translucent"),
];

/// Full cube with one dummy texture on every side.
pub const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t","cullface":"down"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;

/// Full-cube registry with one dummy texture.
pub fn registry() -> BlockRegistry {
    registry_with_storage(false)
}

/// Builds the streaming fixture with optional single chests and furnaces for world storage
/// tests.
pub fn registry_with_storage(chests: bool) -> BlockRegistry {
    let id = |s: &str| s.parse::<ResourceLocation>().expect("test id");
    let names = NAMES
        .iter()
        .copied()
        .chain(PLANTS.iter().map(|&name| (name, "cutout")));
    let mut states: BTreeMap<_, _> = names
        .clone()
        .map(|(n, _)| {
            let src = if n == "slab" {
                r#"{"variants":{"":{"model":"block/slab"}}}"#
            } else {
                r#"{"variants":{"":{"model":"block/cube"}}}"#
            };
            (
                id(n),
                BlockStateFile::from_json(src).expect("test state parses"),
            )
        })
        .collect();
    let mut data: BTreeMap<_, _> = names
        .map(|(n, layer)| {
            let data = if n == "water" {
                BlockDataFile::from_json(WATER_DATA)
            } else if PLANTS.contains(&n) {
                BlockDataFile::from_json(
                    r#"{"hardness":0,"solid":false,"render_layer":"cutout","behaviors":{"needs_support":true}}"#,
                )
            } else if n == "lamp" {
                BlockDataFile::from_json(include_str!(
                    "../../../../assets/content/data/horizon/block/lamp.json"
                ))
            } else {
                BlockDataFile::from_json(&format!(
                    r#"{{"solid":true,"render_layer":"{layer}"}}"#
                ))
            };
            (id(n), data.expect("test data parses"))
        })
        .collect();
    // The shipped torch, which hangs on the block that holds it.
    states.insert(
        id("torch"),
        BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/cube"}}}"#,
        )
        .expect("torch state"),
    );
    data.insert(
        id("torch"),
        BlockDataFile::from_json(include_str!(
            "../../../../assets/content/data/horizon/block/torch.json"
        ))
        .expect("shipped torch data"),
    );
    if chests {
        states.insert(
            id("chest"),
            BlockStateFile::from_json(
                r#"{"variants":{"":{"model":"block/cube"}}}"#,
            )
            .expect("chest state"),
        );
        data.insert(id("chest"), BlockDataFile::from_json(r#"{"solid":true,"render_layer":"opaque","properties":{"facing":["north","south","east","west"]},"behaviors":{"chest":true}}"#).expect("storage behavior"));
        // The shipped furnace, which lights up while it burns.
        states.insert(
            id("furnace"),
            BlockStateFile::from_json(
                r#"{"variants":{"":{"model":"block/cube"}}}"#,
            )
            .expect("furnace state"),
        );
        data.insert(
            id("furnace"),
            BlockDataFile::from_json(include_str!(
                "../../../../assets/content/data/horizon/block/furnace.json"
            ))
            .expect("shipped furnace data"),
        );
    }
    let models = HashMap::from([
        (id("block/cube"), ModelFile::from_json(CUBE).expect("cube")),
        (
            id("block/slab"),
            ModelFile::from_json(&CUBE.replace("[16,16,16]", "[16,8,16]"))
                .expect("slab"),
        ),
    ]);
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
    test_app_with_registry(radius, registry())
}

/// Compiles terrain against the exact registry used by chunk reads and edits.
pub fn test_app_with_registry(radius: i32, registry: BlockRegistry) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, AssetPlugin::default()));
    app.init_asset::<Mesh>().init_asset::<VoxelMaterial>();
    app.init_resource::<VoxelMaterials>();
    let mut config = voxel_worldgen::WorldgenConfig::from_json(include_str!(
        "../../../../assets/content/data/horizon/worldgen/settings.json"
    ))
    .expect("worldgen settings parse");
    config.seed = 20_261_128;
    // This synthetic block registry only defines the base habitat plants.
    config.loose = None;
    if let Some(habitats) = &mut config.habitats {
        habitats.fallen_branch = None;
        habitats.meadow = None;
    }
    let terrain = voxel_worldgen::TerrainGenerator::new(config, &registry)
        .expect("test terrain");
    app.insert_resource(Generator(Arc::new(terrain)));
    app.insert_resource(Items(Arc::new(pickaxe_items(
        &registry,
        ItemDisplay::default(),
    ))));
    app.insert_resource(Blocks(Arc::new(registry)));
    app.insert_resource(
        StreamingConfig::builder()
            .radius(radius)
            .unload_margin(1)
            .max_in_flight(4)
            .mesh_swaps_per_frame(64)
            .build(),
    );
    app.add_plugins(VoxelScenePlugin);
    app.insert_state(GameState::InGame);
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::default(),
        GlobalTransform::default(),
    ));
    app
}

/// Block items plus `horizon:stone_pickaxe`, a single opaque-texel sprite holding one per slot.
pub fn pickaxe_items(
    registry: &BlockRegistry,
    display: ItemDisplay,
) -> ItemRegistry {
    let model = ItemModel::generated(
        TextureRef { base_layer: 0 },
        16,
        |_| true,
        display,
    );
    let pickaxe = (
        "stone_pickaxe".parse().expect("item id"),
        ItemDataFile {
            max_stack_size: 1,
            tool: None,
            max_damage: std::num::NonZeroU16::new(131),
        },
        model,
    );
    ItemRegistry::build(registry, ItemDisplay::default(), [pickaxe])
        .expect("test items")
}

/// The item called `name`: a block name or `stone_pickaxe`.
#[allow(dead_code, reason = "only the stack and chest targets name items")]
pub fn item(app: &App, name: &str) -> Item {
    app.world()
        .resource::<Items>()
        .0
        .by_name(&name.parse().expect("item id"))
        .expect("fixture knows the item")
}

/// Moves the anchor to `pos`.
#[allow(
    dead_code,
    reason = "shared fixture; only the streaming test crates move the anchor"
)]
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

/// Decodes every vertex of a packed voxel mesh, or `None` for other meshes.
#[allow(
    dead_code,
    reason = "shared fixture; only the mesh-inspecting test crates decode vertices"
)]
pub fn decode_mesh(mesh: &Mesh) -> Option<Vec<voxel_mesh::PackedVertex>> {
    let bevy::mesh::VertexAttributeValues::Uint32x4(words) =
        mesh.attribute(voxel_render::PACKED_VERTEX)?
    else {
        return None;
    };
    Some(
        words
            .iter()
            .map(|&w| voxel_mesh::PackedVertex::from(w))
            .collect(),
    )
}
