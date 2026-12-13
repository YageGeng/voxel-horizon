//! Headless player fixture: a stone floor below y=0 and air above.
#![allow(dead_code, reason = "each test binary uses a subset of the helpers")]

pub mod shipped;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bevy::input::{
    ButtonState, InputPlugin,
    keyboard::{Key, KeyboardInput, NativeKey},
};
use bevy::picking::backend::HitData;
use bevy::picking::events::{Pointer, PointerClick, PointerPress};
use bevy::picking::pointer::{Location, PointerButton, PointerId};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{
    CursorGrabMode, CursorOptions, PrimaryWindow, WindowEvent, WindowRef,
};
use voxel_assets::{
    Blocks, Hotbar, ItemRegistry, Items, Recipes, Translations,
};
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson,
    ItemDataFile, ItemDisplay, ItemModel, ModelFile, RegistryBuilder,
    ResourceLocation, TagFile, TextureRef, TextureTable, ToolFile,
};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_inventory::{
    ContainerMenu, Ingredient, ItemFilter, ItemStack, MenuSlot, Recipe,
    RecipeBook, Section, SectionKind, Smelting,
};
use voxel_player::{
    Inventory, Item, Look, PhysicsPos, Player, VoxelPlayerPlugin,
};
use voxel_state::GameState;
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, Generator, WorldgenConfig,
};

const NAMES: &[&str] = &[
    "birch_leaves",
    "birch_log",
    "coal_ore",
    "dirt",
    "grass",
    "gravel",
    "iron_ore",
    // The shared stone-tier tag also includes source iron clusters.
    "veloren_iron",
    "leaves",
    "sand",
    "snow",
    "snowy_grass",
    "stone",
];

/// Shipped ground cover represented by selectable, non-solid blocks in the player fixture.
pub const GROUND_COVER: [&str; 10] = [
    // Include the source sprite block referenced by the shipped ground-cover tag.
    "veloren_flora",
    "short_grass",
    "tall_grass",
    "seed_grass",
    "poppy",
    "fern",
    "reed",
    "meadow_clover",
    "meadow_yarrow",
    "meadow_tussock",
];

/// Full cube with one dummy texture on every side.
const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t","cullface":"down"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;

/// Upper half slab, so the eye-level ray of the mining scene strikes its side.
const SLAB_TOP: &str = r#"{"elements":[{"from":[0,8,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;
const LOG: &str = r#"{"variants":{
    "axis=y":{"model":"block/cube"},
    "axis=x":{"model":"block/cube","x":90,"y":90},
    "axis=z":{"model":"block/cube","x":90}}}"#;

const SOLID: &str = r#"{"solid":true,"render_layer":"opaque"}"#;

/// Full-cube registry plus an axis-rotatable log.
pub fn registry() -> BlockRegistry {
    registry_with_chest("test_chest")
}

/// Names the storage block explicitly so starter-chest tests can opt into its content contract.
pub fn registry_with_chest(chest: &str) -> BlockRegistry {
    let id = |s: &str| s.parse::<ResourceLocation>().expect("test id");
    let cube_state = r#"{"variants":{"":{"model":"block/cube"}}}"#;
    let mut states: BTreeMap<_, _> = NAMES
        .iter()
        .map(|n| {
            (
                id(n),
                BlockStateFile::from_json(cube_state).expect("state parses"),
            )
        })
        .collect();
    let mut data: BTreeMap<_, _> = NAMES
        .iter()
        .map(|n| (id(n), BlockDataFile::from_json(SOLID).expect("data parses")))
        .collect();
    // Mining exercises the shipped short and zero durations alongside legacy default-hardness stone.
    for (name, source) in [
        (
            "glass",
            include_str!(
                "../../../../assets/content/data/horizon/block/glass.json"
            ),
        ),
        (
            "leaves",
            include_str!(
                "../../../../assets/content/data/horizon/block/leaves.json"
            ),
        ),
        (
            "gravel",
            include_str!(
                "../../../../assets/content/data/horizon/block/gravel.json"
            ),
        ),
        (
            "dirt",
            include_str!(
                "../../../../assets/content/data/horizon/block/dirt.json"
            ),
        ),
        // Shipped ore needs the pickaxe to drop.
        (
            "iron_ore",
            include_str!(
                "../../../../assets/content/data/horizon/block/iron_ore.json"
            ),
        ),
        // The shipped torch, which hangs on whatever holds it.
        (
            "torch",
            include_str!(
                "../../../../assets/content/data/horizon/block/torch.json"
            ),
        ),
        // The shipped loose stones, picked up by hand.
        (
            "rock",
            include_str!(
                "../../../../assets/content/data/horizon/block/rock.json"
            ),
        ),
        (
            "flint",
            include_str!(
                "../../../../assets/content/data/horizon/block/flint.json"
            ),
        ),
    ]
    .into_iter()
    .chain(GROUND_COVER.map(|name| {
        (
            name,
            include_str!(
                "../../../../assets/content/data/horizon/block/tall_grass.json"
            ),
        )
    })) {
        data.insert(
            id(name),
            BlockDataFile::from_json(source).expect("shipped mining data"),
        );
        states.insert(
            id(name),
            BlockStateFile::from_json(cube_state).expect("test cube"),
        );
    }
    states.insert(
        id(chest),
        BlockStateFile::from_json(cube_state).expect("chest state"),
    );
    let chest_data = if chest == "chest" {
        include_str!("../../../../assets/content/data/horizon/block/chest.json")
    } else {
        r#"{"solid":true,"render_layer":"opaque","behaviors":{"chest":true}}"#
    };
    data.insert(
        id(chest),
        BlockDataFile::from_json(chest_data).expect("chest fixture"),
    );
    // The shipped crafting table under a name that sorts last, so the numbers of the other
    // blocks stay put.
    states.insert(
        id("workbench"),
        BlockStateFile::from_json(cube_state).expect("workbench state"),
    );
    // The shipped furnace, which burns like vanilla.
    states.insert(
        id("furnace"),
        BlockStateFile::from_json(cube_state).expect("furnace state"),
    );
    data.insert(
        id("furnace"),
        BlockDataFile::from_json(include_str!(
            "../../../../assets/content/data/horizon/block/furnace.json"
        ))
        .expect("shipped furnace data"),
    );
    data.insert(
        id("workbench"),
        BlockDataFile::from_json(include_str!(
            "../../../../assets/content/data/horizon/block/crafting_table.json"
        ))
        .expect("shipped crafting table data"),
    );
    states.insert(
        id("slab"),
        BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/slab_top"}}}"#,
        )
        .expect("slab state parses"),
    );
    data.insert(
        id("slab"),
        BlockDataFile::from_json(
            r#"{"hardness":0.3,"solid":true,"render_layer":"opaque"}"#,
        )
        .expect("slab data parses"),
    );
    states.insert(
        id("log"),
        BlockStateFile::from_json(LOG).expect("log parses"),
    );
    data.insert(
        id("log"),
        BlockDataFile::from_json(
            r#"{"properties":{"axis":["y","x","z"]},"solid":true,"render_layer":"opaque"}"#,
        )
        .expect("log data parses"),
    );
    // Non-solid, unselectable blocks: water may be replaced, rail not. Water is the shipped
    // fluid, so swimming sees its levels.
    for (name, source) in [
        (
            "water",
            include_str!(
                "../../../../assets/content/data/horizon/block/water.json"
            ),
        ),
        (
            "rail",
            r#"{"solid":false,"selectable":false,"render_layer":"cutout"}"#,
        ),
    ] {
        states.insert(
            id(name),
            BlockStateFile::from_json(cube_state).expect("state parses"),
        );
        data.insert(
            id(name),
            BlockDataFile::from_json(source).expect("data parses"),
        );
    }
    // A replaceable, unselectable connected kind exercises placement through its own cell.
    states.insert(
        id("vine"),
        BlockStateFile::from_json(cube_state).expect("vine model parses"),
    );
    data.insert(
        id("vine"),
        BlockDataFile::from_json(
            r#"{
        "properties":{"east":["false","true"],"west":["false","true"],
                      "north":["false","true"],"south":["false","true"]},
        "solid":false,"selectable":false,"render_layer":"cutout",
        "behaviors":{"connects_to":"horizon:support"}
    }"#,
        )
        .expect("connected vine data parses"),
    );
    let tags = BTreeMap::from([
        (
            id("ground_cover"),
            TagFile::from_json(include_str!("../../../../assets/content/data/horizon/tags/block/ground_cover.json"))
                .expect("ground cover tag"),
        ),
        (
            id("replaceable"),
            TagFile::from_json(
                r##"{"values":["horizon:water","horizon:vine","#horizon:ground_cover"]}"##,
            )
            .expect("replaceable tag parses"),
        ),
        (
            id("support"),
            TagFile::from_json(r#"{"values":["horizon:stone"]}"#)
                .expect("support tag parses"),
        ),
        // Only the shipped ore, so the legacy stone's timing ignores the pickaxe.
        (
            id("mineable/pickaxe"),
            TagFile::from_json(r#"{"values":["horizon:iron_ore"]}"#)
                .expect("pickaxe tag parses"),
        ),
        (
            id("needs_stone_tool"),
            TagFile::from_json(include_str!("../../../../assets/content/data/horizon/tags/block/needs_stone_tool.json"))
                .expect("shipped tier tag"),
        ),
        (
            id("incorrect_for_wooden_tool"),
            TagFile::from_json(include_str!("../../../../assets/content/data/horizon/tags/block/incorrect_for_wooden_tool.json"))
                .expect("shipped tier tag"),
        ),
    ]);
    let models = HashMap::from([
        (
            id("block/cube"),
            ModelFile::from_json(CUBE).expect("model parses"),
        ),
        (
            id("block/slab_top"),
            ModelFile::from_json(SLAB_TOP).expect("slab model parses"),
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
        .tags(&tags)
        .build()
        .build()
        .expect("registry builds")
}

/// Block items plus `horizon:stone_pickaxe`, a single opaque-texel sprite holding one per
/// slot that mines `mineable/pickaxe` at the shipped speed, the `horizon:raw_iron` the
/// shipped ore drops, `horizon:planks` and `horizon:stick` to craft with, and
/// `horizon:iron_ingot` and `horizon:coal` for the furnace, and the shipped
/// `horizon:wooden_pickaxe`, too weak for iron ore.
pub fn pickaxe_items(
    registry: &BlockRegistry,
    display: ItemDisplay,
) -> ItemRegistry {
    let model = || {
        ItemModel::generated(
            TextureRef { base_layer: 0 },
            16,
            |_| true,
            display,
        )
    };
    let pickaxe = (
        "stone_pickaxe".parse().expect("item id"),
        ItemDataFile {
            max_stack_size: 1,
            tool: Some(ToolFile {
                mineable: "mineable/pickaxe".parse().expect("tag id"),
                speed: 4.0,
                incorrect_for_drops: None,
            }),
            max_damage: std::num::NonZeroU16::new(131),
        },
        model(),
    );
    let wooden = (
        "wooden_pickaxe".parse().expect("item id"),
        ItemDataFile {
            max_stack_size: 1,
            tool: Some(ToolFile {
                mineable: "mineable/pickaxe".parse().expect("tag id"),
                speed: 2.0,
                incorrect_for_drops: Some(
                    "incorrect_for_wooden_tool".parse().expect("tag id"),
                ),
            }),
            max_damage: std::num::NonZeroU16::new(59),
        },
        model(),
    );
    let material = |name: &str| {
        (name.parse().expect("item id"), ItemDataFile::BLOCK, model())
    };
    ItemRegistry::build(
        registry,
        ItemDisplay::default(),
        [
            pickaxe,
            material("raw_iron"),
            material("planks"),
            material("stick"),
            material("iron_ingot"),
            material("coal"),
            material("flint_knife_blade"),
            wooden,
        ],
    )
    .expect("test items")
}

/// Two knapping recipes over flint, both making a knife blade: recipe 0 keeps only the
/// top-left cell, so 99 cells come off; recipe 1 keeps all but the last cell, so one does.
pub fn knapping(items: &ItemRegistry) -> voxel_assets::KnappingRecipes {
    let item = |name: &str| {
        items
            .by_name(&name.parse().expect("item id"))
            .expect("fixture item")
    };
    let flint = item("flint");
    let pattern = |keep: &dyn Fn(usize) -> bool| {
        let rows: Vec<String> = (0..10)
            .map(|row| {
                (0..10)
                    .map(|col| if keep(row * 10 + col) { '#' } else { '_' })
                    .collect()
            })
            .collect();
        voxel_inventory::KnappingPattern::parse(&rows).expect("fixture pattern")
    };
    let recipe = |pattern| voxel_inventory::KnappingRecipe {
        ingredient: Ingredient::from(flint),
        pattern,
        result: ItemStack::new(item("flint_knife_blade"), 1),
    };
    voxel_assets::KnappingRecipes(vec![
        recipe(pattern(&|cell| cell == 0)),
        recipe(pattern(&|cell| cell != 99)),
    ])
}

/// Vanilla recipes over the fixture's items: a log makes four planks, two stacked planks four
/// sticks, and planks over sticks the stone pickaxe, which needs a 3×3 grid. Raw iron
/// smelts to an iron ingot; coal burns 1600 ticks and planks 300.
pub fn recipes(items: &ItemRegistry) -> Recipes {
    let item = |name: &str| {
        items
            .by_name(&name.parse().expect("item id"))
            .expect("fixture item")
    };
    let [log, planks, stick, pickaxe, raw_iron, ingot, coal] = [
        "log",
        "planks",
        "stick",
        "stone_pickaxe",
        "raw_iron",
        "iron_ingot",
        "coal",
    ]
    .map(item);
    Recipes(
        RecipeBook::from_iter(
            [
                Recipe::shapeless(vec![log.into()], ItemStack::new(planks, 4)),
                Recipe::shaped(
                    &["#", "#"],
                    [("#", Ingredient::from(planks))],
                    ItemStack::new(stick, 4),
                ),
                Recipe::shaped(
                    &["###", " | ", " | "],
                    [("#", Ingredient::from(planks)), ("|", stick.into())],
                    ItemStack::new(pickaxe, 1),
                ),
            ]
            .into_iter()
            .map(|recipe| recipe.expect("fixture recipe")),
        )
        .with_smelting([Smelting::new(raw_iron.into(), ingot, 200)
            .expect("fixture smelting")])
        .with_fuels([(coal.id(), 1600), (planks.id(), 300)]),
    )
}

/// The item called `name`: a block name or one of [`pickaxe_items`]' own.
pub fn item(app: &App, name: &str) -> Item {
    app.world()
        .resource::<Items>()
        .0
        .by_name(&name.parse().expect("item id"))
        .expect("fixture knows the item")
}

/// State id of `name`.
pub fn id(app: &App, name: &str) -> BlockId {
    let r = &app.world().resource::<Blocks>().0;
    r.default_state(r.block_by_name(name).expect("known block"))
}

/// The shipped English and Chinese text, as the content pack would load it.
pub fn translations() -> Translations {
    let mut translations = Translations::default();
    for (file, text) in [
        (
            "horizon:en_us",
            include_str!(
                "../../../../assets/content/assets/horizon/lang/en_us.json"
            ),
        ),
        (
            "horizon:zh_cn",
            include_str!(
                "../../../../assets/content/assets/horizon/lang/zh_cn.json"
            ),
        ),
    ] {
        translations.merge(
            &file.parse().expect("language file id"),
            serde_json::from_str(text).expect("shipped language file"),
        );
    }
    translations
}

/// Headless player with an optional stone floor and air above it.
pub fn player_app(with_floor: bool) -> App {
    player_app_with_registry(with_floor, registry())
}

/// Starts the same player systems using the supplied content pack.
pub fn player_app_with_registry(
    with_floor: bool,
    registry: BlockRegistry,
) -> App {
    player_app_with_settings(with_floor, registry, |_| {})
}

/// Creates a fresh world with any test settings installed before the game-entry systems choose spawn.
pub fn player_app_with_settings(
    with_floor: bool,
    registry: BlockRegistry,
    configure: impl FnOnce(&mut WorldgenConfig),
) -> App {
    let mut app = player_app_unstarted(with_floor, registry, configure);
    app.update();
    app
}

/// The player app before its first update, which enters the world and spawns the player.
pub fn player_app_unstarted(
    with_floor: bool,
    registry: BlockRegistry,
    configure: impl FnOnce(&mut WorldgenConfig),
) -> App {
    player_app_prepared(with_floor, registry, configure, |_| {})
}

/// [`player_app_unstarted`], with `prepare` run on the app before the player plugins build.
pub fn player_app_prepared(
    with_floor: bool,
    registry: BlockRegistry,
    configure: impl FnOnce(&mut WorldgenConfig),
    prepare: impl FnOnce(&mut App),
) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        InputPlugin,
        AssetPlugin::default(),
        bevy::transform::TransformPlugin,
    ));
    prepare(&mut app);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1.0 / 64.0),
    ));
    let registry = Arc::new(registry);
    // Use a flat regional profile to isolate gameplay from changes to the shipping relief.
    let mut config: WorldgenConfig = WorldgenConfig::from_json(include_str!(
        "../../../voxel-worldgen/tests/fixtures/flat.json"
    ))
    .expect("worldgen parses");
    config.seed = 20_261_128;
    configure(&mut config);
    let generator =
        Generator::from_config(config, &registry).expect("player test terrain");
    app.insert_resource(generator);
    let log = registry.block_by_name("log").expect("log block");
    app.insert_resource(Hotbar(vec![log]));
    let items = pickaxe_items(&registry, ItemDisplay::default());
    app.insert_resource(recipes(&items));
    app.insert_resource(knapping(&items));
    app.insert_resource(Items(Arc::new(items)));
    app.insert_resource(Blocks(registry));
    app.insert_resource(translations());
    app.init_resource::<ChunkMap>();
    if !app.is_plugin_added::<voxel_scene::DroppedItemPlugin>() {
        app.add_plugins(voxel_scene::DroppedItemPlugin);
    }
    app.add_plugins((voxel_ui::SettingsUi, VoxelPlayerPlugin));
    app.insert_state(GameState::InGame);
    if with_floor {
        load_floor(&mut app);
    }
    app
}

/// The entity that receives this client's input.
pub fn local_player(world: &World) -> Entity {
    QueryState::<Entity, With<voxel_player::LocalPlayer>>::try_new(world)
        .expect("local player component registered")
        .single(world)
        .expect("one local player")
}

/// Reads a component from the local player.
pub fn local_component<C: Component>(app: &App) -> &C {
    let world = app.world();
    world
        .get::<C>(local_player(world))
        .expect("local player component")
}

/// Mutably borrows a component from the local player.
pub fn local_component_mut<
    C: Component<Mutability = bevy::ecs::component::Mutable>,
>(
    app: &mut App,
) -> Mut<'_, C> {
    let player = local_player(app.world());
    app.world_mut()
        .get_mut::<C>(player)
        .expect("local player component")
}

/// The local player's inventory.
pub fn inventory(app: &App) -> &Inventory {
    local_component(app)
}

/// The local player's inventory with its change-detection ticks.
pub fn inventory_ref(app: &App) -> Ref<'_, Inventory> {
    let world = app.world();
    world
        .entity(local_player(world))
        .get_ref()
        .expect("player inventory")
}

/// The local player's inventory for staging an input test.
pub fn inventory_mut(app: &mut App) -> Mut<'_, Inventory> {
    local_component_mut(app)
}

/// Loads a level stone floor and a clear chunk above it, using the active content pack.
pub fn load_floor(app: &mut App) {
    let stone = id(app, "stone");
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

/// Teleports the player's feet to `pos`.
pub fn place_player(app: &mut App, pos: Vec3) {
    let world = app.world_mut();
    let mut q = world
        .query_filtered::<&mut PhysicsPos, With<voxel_player::LocalPlayer>>();
    for mut p in q.iter_mut(world) {
        p.prev = pos;
        p.curr = pos;
    }
}

/// Swaps two bag slots through a one-section menu, which moves a stack into an empty slot.
pub fn swap_slots(inventory: &mut Inventory, a: usize, b: usize) {
    const BAG: &[Section] = &[Section {
        container: 0,
        cells: 0..Inventory::SLOTS,
        moves: &[],
        kind: SectionKind::Slots(ItemFilter::Any),
    }];
    let Inventory { slots, carried, .. } = inventory;
    let at = |index| MenuSlot { section: 0, index };
    ContainerMenu::new(BAG, carried)
        .with(slots)
        .swap(at(a), at(b));
}

/// Current feet position.
pub fn feet(app: &mut App) -> Vec3 {
    let world = app.world_mut();
    let mut q =
        world.query_filtered::<&PhysicsPos, With<voxel_player::LocalPlayer>>();
    q.iter(world).next().expect("player exists").curr
}

/// Turns the player's eyes toward the world point `at`.
pub fn look_at(app: &mut App, at: Vec3) {
    let dir = (at - feet(app) - Vec3::Y * Player::EYE_HEIGHT).normalize();
    let world = app.world_mut();
    let mut q =
        world.query_filtered::<&mut Look, With<voxel_player::LocalPlayer>>();
    for mut look in q.iter_mut(world) {
        look.yaw = (-dir.x).atan2(-dir.z);
        look.pitch = dir.y.asin();
    }
}

/// Sends a physical key through the same input stage as the window.
pub fn key(app: &mut App, code: KeyCode, state: ButtonState) {
    let world = app.world_mut();
    let window = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .unwrap_or(Entity::PLACEHOLDER);
    let event = KeyboardInput {
        key_code: code,
        logical_key: Key::Unidentified(NativeKey::Unidentified),
        state,
        text: None,
        repeat: false,
        window,
    };
    world.write_message(event.clone());
    world.write_message(WindowEvent::from(event));
}

/// Presses and releases `code` over two frames.
pub fn tap(app: &mut App, code: KeyCode) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        key(app, code, state);
        app.update();
    }
}

/// The entity called `name`, if one exists.
pub fn named(app: &mut App, name: &str) -> Option<Entity> {
    let world = app.world_mut();
    world
        .query::<(Entity, &Name)>()
        .iter(world)
        .find(|(_, n)| n.as_str() == name)
        .map(|(entity, _)| entity)
}

/// Press the control or list entry called `name`, then let the frame apply it.
pub fn press(app: &mut App, name: &str) {
    let entity = named(app, name).expect("the pressed entity exists");
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity });
    app.update();
}

/// Spawns the focused window with its cursor captured, as in play.
pub fn capture(app: &mut App) -> Entity {
    app.world_mut()
        .spawn((
            Window::default(),
            PrimaryWindow,
            CursorOptions {
                grab_mode: CursorGrabMode::Locked,
                visible: false,
                ..default()
            },
        ))
        .id()
}

/// Presses and clicks `button` on the entity named `name`, as the picking backend reports a
/// real click over `window`.
pub fn click_named(
    app: &mut App,
    window: Entity,
    name: &str,
    button: PointerButton,
) {
    let target = named(app, name).expect("clicked entity exists");
    let location = Location {
        target: bevy::camera::NormalizedRenderTarget::Window(
            WindowRef::Entity(window)
                .normalize(Some(window))
                .expect("window target"),
        ),
        position: Vec2::ZERO,
    };
    let pointer = Pointer::new(PointerId::Mouse, location);
    let hit = HitData::new(window, 0.0, None, None);
    app.world_mut().trigger(PointerPress {
        entity: target,
        pointer: pointer.clone(),
        button,
        hit: hit.clone(),
        count: 1,
    });
    app.world_mut().trigger(PointerClick {
        entity: target,
        pointer,
        button,
        hit,
        duration: Duration::from_millis(10),
        count: 1,
    });
    app.update();
}
