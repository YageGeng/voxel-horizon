//! Headless avatar fixtures for held items, avatar loading and menu input.
#![allow(
    dead_code,
    reason = "each avatar test binary uses a subset of the fixtures"
)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bevy::input::{
    ButtonState, InputPlugin,
    keyboard::{Key, KeyboardInput, NativeKey},
};
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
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
    Blocks, ItemRegistry, Items, KnappingRecipes, Translations,
};
use voxel_avatar::{AvatarLibrary, AvatarPlugin, AvatarRoot};
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson,
    ItemDataFile, ItemDisplay, ItemModel, ModelFile, RegistryBuilder,
    ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_inventory::{
    ContainerMenu, Ingredient, ItemFilter, ItemStack, KnappingPattern,
    KnappingRecipe, MenuSlot, Section, SectionKind,
};
use voxel_player::{Inventory, Item, PhysicsPos, Player, VoxelPlayerPlugin};
use voxel_scene::DroppedItemPlugin;
use voxel_state::GameState;
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, Generator, WorldgenConfig,
};

/// Bakes the stone floor, the flint used for knapping and the torch used for held light.
fn registry() -> BlockRegistry {
    let id = |name: &str| name.parse::<ResourceLocation>().expect("block id");
    let state = BlockStateFile::from_json(
        r#"{"variants":{"":{"model":"block/cube"}}}"#,
    )
    .expect("fixture blockstate");
    let data: BTreeMap<_, _> = [
        ("stone", r#"{"solid":true,"render_layer":"opaque"}"#),
        (
            "flint",
            include_str!(
                "../../../../assets/content/data/horizon/block/flint.json"
            ),
        ),
        (
            "torch",
            include_str!(
                "../../../../assets/content/data/horizon/block/torch.json"
            ),
        ),
    ]
    .into_iter()
    .map(|(name, json)| {
        (
            id(name),
            BlockDataFile::from_json(json).expect("fixture block"),
        )
    })
    .collect();
    let states = data.keys().map(|id| (id.clone(), state.clone())).collect();
    let cube = ModelFile::from_json(
        r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
            "up":{"texture":"block/t","cullface":"up"},
            "down":{"texture":"block/t","cullface":"down"},
            "north":{"texture":"block/t","cullface":"north"},
            "south":{"texture":"block/t","cullface":"south"},
            "east":{"texture":"block/t","cullface":"east"},
            "west":{"texture":"block/t","cullface":"west"}
        }}]}"#,
    )
    .expect("fixture cube");
    RegistryBuilder::builder()
        .states(&states)
        .data(&data)
        .models(&HashMap::from([(id("block/cube"), cube)]))
        .textures(&TextureTable(HashMap::from([(
            id("block/t"),
            TextureRef { base_layer: 0 },
        )])))
        .tags(&BTreeMap::new())
        .build()
        .build()
        .expect("avatar block registry")
}

/// Adds the pickaxe, stick and knife blade with generated models in the given hand poses.
pub fn pickaxe_items(
    blocks: &BlockRegistry,
    display: ItemDisplay,
) -> ItemRegistry {
    let pickaxe = ItemDataFile {
        max_stack_size: 1,
        max_damage: std::num::NonZeroU16::new(131),
        tool: None,
    };
    let generated = [
        ("stone_pickaxe", pickaxe),
        ("stick", ItemDataFile::BLOCK),
        ("flint_knife_blade", ItemDataFile::BLOCK),
    ]
    .map(|(name, data)| {
        (
            name.parse().expect("item id"),
            data,
            ItemModel::generated(
                TextureRef { base_layer: 0 },
                16,
                |_| true,
                display,
            ),
        )
    });
    ItemRegistry::build(blocks, ItemDisplay::default(), generated)
        .expect("avatar item registry")
}

/// Resolves an item by its content name.
pub fn item(app: &App, name: &str) -> Item {
    app.world()
        .resource::<Items>()
        .0
        .by_name(&name.parse().expect("item id"))
        .expect("fixture item")
}

/// Creates a headless player app before its first update.
pub fn player_app_unstarted() -> App {
    player_app_prepared(|_| {})
}

/// Stages a stone floor and lets the caller register assets before the player plugins build.
fn player_app_prepared(prepare: impl FnOnce(&mut App)) -> App {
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

    // Spawn selection uses the same flat terrain as the staged chunks, with feet at y = 0.
    let config = WorldgenConfig::from_json(
        r#"{
        "generator_version": "regional",
        "seed": 20261128,
        "continent_frequency": 0.0, "detail_frequency": 0.0,
        "mountain_frequency": 0.0, "biome_frequency": 0.0,
        "height_spline": [[-1.0, -1.0], [1.0, -1.0]],
        "snow_line": 255, "dirt_depth": 1, "tree_chance": 0.0,
        "cave_frequency": 0.0, "cave_threshold": 0.0, "cave_min_depth": 1,
        "ores": [],
        "blocks": {"grass":"stone", "dirt":"stone",
                   "stone":"stone", "sand":"stone", "snow":"stone",
                   "log":"stone", "leaves":"stone"}
    }"#,
    )
    .expect("flat avatar terrain settings");
    let blocks = registry();
    let generator =
        Generator::from_config(config, &blocks).expect("flat avatar terrain");
    let stone = blocks
        .default_state(blocks.block_by_name("stone").expect("stone block"));
    app.insert_resource(generator);
    app.insert_resource(Items(Arc::new(pickaxe_items(
        &blocks,
        ItemDisplay::default(),
    ))));
    app.insert_resource(Blocks(Arc::new(blocks)));

    // The first recipe keeps one cell; the second finishes when the last cell is removed.
    let ingredient = Ingredient::from(item(&app, "flint"));
    let blade = item(&app, "flint_knife_blade");
    let knapping = [false, true].map(|finish_in_one_hit| {
        let rows: Vec<String> = (0..10)
            .map(|row| {
                (0..10)
                    .map(|col| {
                        let cell = row * 10 + col;
                        let keep = if finish_in_one_hit {
                            cell != 99
                        } else {
                            cell == 0
                        };
                        if keep { '#' } else { '_' }
                    })
                    .collect()
            })
            .collect();
        KnappingRecipe {
            ingredient: ingredient.clone(),
            pattern: KnappingPattern::parse(&rows)
                .expect("fixture knapping pattern"),
            result: ItemStack::new(blade, 1),
        }
    });
    app.insert_resource(KnappingRecipes(knapping.into()));

    // Menu tests exercise the labels from the shipped localization files.
    let mut translations = Translations::default();
    for (name, json) in [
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
            &name.parse().expect("language id"),
            serde_json::from_str(json).expect("shipped translations"),
        );
    }
    app.insert_resource(translations);

    let mut chunks = ChunkMap::default();
    for (pos, block) in [(IVec3::NEG_Y, stone), (IVec3::ZERO, BlockId::AIR)] {
        let pos = ChunkPos(pos);
        let entity = app
            .world_mut()
            .spawn((
                ChunkEntity,
                ChunkCoord(pos),
                ChunkData(Arc::new(Chunk::Uniform(block))),
            ))
            .id();
        chunks.0.insert(pos, entity);
    }
    app.insert_resource(chunks);
    app.add_plugins((
        DroppedItemPlugin,
        voxel_ui::SettingsUi,
        VoxelPlayerPlugin,
    ));
    app.insert_state(GameState::InGame);
    app
}

/// Teleports the player's feet without interpolating from the previous position.
pub fn place_player(app: &mut App, pos: Vec3) {
    let world = app.world_mut();
    let mut players = world.query_filtered::<&mut PhysicsPos, With<Player>>();
    for mut feet in players.iter_mut(world) {
        feet.prev = pos;
        feet.curr = pos;
    }
}

/// Swaps two bag slots, including when one is empty.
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

/// Sends a key through the input and window message paths used by player controls.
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

/// Presses and releases a key on separate frames.
pub fn tap(app: &mut App, code: KeyCode) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        key(app, code, state);
        app.update();
    }
}

/// Finds the entity with the given name, if it exists.
pub fn named(app: &mut App, name: &str) -> Option<Entity> {
    let world = app.world_mut();
    world
        .query::<(Entity, &Name)>()
        .iter(world)
        .find(|(_, label)| label.as_str() == name)
        .map(|(entity, _)| entity)
}

/// Activates a named control and runs the frame that applies it.
pub fn press(app: &mut App, name: &str) {
    let entity = named(app, name).expect("pressed control");
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity });
    app.update();
}

/// Represents a focused window with a locked cursor using headless ECS components.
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

/// Sends the picking press and click events for a named control.
pub fn click_named(
    app: &mut App,
    window: Entity,
    name: &str,
    button: PointerButton,
) {
    let target = named(app, name).expect("clicked control");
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

/// A player app on a floor whose player wears a model, read from the model folder
/// `models`; the saved choice is in effect from the first update.
pub fn avatar_app(models: &Path) -> App {
    let mut app = player_app_prepared(|app| {
        // With these stores present the avatar plugin draws the model.
        app.init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<SkinnedMeshInverseBindposes>();
    });
    app.add_plugins(AvatarPlugin)
        .insert_resource(AvatarLibrary::new(Some(models.to_owned())));
    app
}

/// The most frames a test waits for the model folder to be listed or a model to load.
const PATIENCE: usize = 400;

/// Runs frames until no model is loading and an avatar is worn.
pub fn settle(app: &mut App) {
    let settled = (0..PATIENCE).any(|_| {
        app.update();
        let loading =
            app.world().resource::<AvatarLibrary>().loading().is_some();
        let world = app.world_mut();
        let worn = world.query::<&AvatarRoot>().iter(world).count();
        !loading && worn > 0
    });
    assert!(settled, "the avatar never settled");
    app.update();
}

/// Runs frames until the model folder's listing in progress is done.
pub fn listed(app: &mut App) {
    let done = (0..PATIENCE).any(|_| {
        app.update();
        !app.world().resource::<AvatarLibrary>().scanning()
    });
    assert!(done, "the models were never listed");
}

/// Copies folder `from` into `to`.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("copy folder");
    for entry in std::fs::read_dir(from).expect("source folder") {
        let path = entry.expect("source entry").path();
        let target = to.join(path.file_name().expect("named entry"));
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("copy file");
        }
    }
}

/// A fresh model folder for test `name` holding `copy`, the shipped default model renamed
/// `Copy`, and `bad`, whose index does not parse.
pub fn avatar_models(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("voxel-models-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let shipped =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/ysm/default");
    copy_dir(&shipped, &dir.join("copy"));
    let manifest = dir.join("copy/ysm.json");
    let json = std::fs::read_to_string(&manifest)
        .expect("copied index")
        .replacen(r#""name": "Default""#, r#""name": "Copy""#, 1);
    std::fs::write(&manifest, json).expect("renamed index");
    std::fs::create_dir_all(dir.join("bad")).expect("bad model folder");
    std::fs::write(dir.join("bad/ysm.json"), "{").expect("bad index");
    dir
}

/// Finds the entity controlled by the client in the headless fixture.
pub fn local_player(world: &World) -> Entity {
    QueryState::<Entity, With<voxel_player::LocalPlayer>>::try_new(world)
        .expect("local player component registered")
        .single(world)
        .expect("one local player")
}

/// Mutably borrows the local player's inventory.
pub fn inventory_mut(app: &mut App) -> Mut<'_, voxel_player::Inventory> {
    let player = local_player(app.world());
    app.world_mut().get_mut(player).expect("player inventory")
}
