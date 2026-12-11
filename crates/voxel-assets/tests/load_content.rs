//! Loads content folders headlessly and checks the resulting resources.

use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::{ShaderBuffer, ShaderBufferData};
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    BlockTextures, Blocks, ContentFailure, GameState, Generator, Hotbar,
    ItemIcons, ItemRegistry, Items, Recipes, SoundBank, Translations,
    VoxelAssetsPlugin, WorldSeed,
};
use voxel_block::{BiomeTint, DisplayTransform, Face, Layer, SupportType};
use voxel_inventory::{Item, ItemStack};
use voxel_worldgen::WorldgenConfig;

const PACK_SETTINGS: &str =
    include_str!("../../../assets/content/data/horizon/worldgen/settings.json");

fn app_for(dir: &str) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/{dir}", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        VoxelAssetsPlugin,
    ));
    // bevy_render registers the PNG loader in windowed apps; headless
    // tests register it themselves.
    // bevy_render owns the storage buffer asset type too.
    app.init_asset::<ShaderBuffer>();
    app.register_asset_loader(
        ImageLoader::new(CompressedImageFormats::empty()),
    );
    app.finish();
    app.cleanup();
    app
}

/// The shipped item `horizon:<name>`.
fn shipped(items: &ItemRegistry, name: &str) -> Item {
    items
        .by_name(&format!("horizon:{name}").parse().expect("an item id"))
        .expect("the pack ships the item")
}

/// Updates until the app enters `InGame`, exits, or gives up.
fn run_until_settled(app: &mut App) {
    for _ in 0..500 {
        app.update();
        let in_game = *app.world().resource::<State<GameState>>().get()
            == GameState::InGame;
        if in_game || app.should_exit().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn real_content_reaches_in_game() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
    let sounds = app.world().resource::<SoundBank>();
    let sources = app.world().resource::<Assets<AudioSource>>();
    for name in [
        "horizon:ui.chime",
        "horizon:ambient.wind",
        "horizon:music.dusk",
    ] {
        let variant = sounds.select(&name.parse().unwrap()).expect(name);
        assert!(sources.contains(variant.clip.handle().id()), "{name}");
    }
    let blocks = app.world().resource::<Blocks>();
    assert!(blocks.0.block_by_name("gravel").is_some());
    assert_eq!(blocks.0.block_count(), 39);
    let slots = &app.world().resource::<Hotbar>().0;
    assert_eq!(blocks.0.block(slots[3]).name.to_string(), "horizon:lamp");
    let lamp = blocks.0.default_state(slots[3]);
    assert_eq!(blocks.0.emissions().level(lamp), 15);
    // A torch glows like vanilla in every state: standing on a post's top, or hung on the
    // whole face of the wall behind it.
    let torch = blocks.0.block_by_name("torch").expect("shipped torch");
    let standing = blocks.0.default_state(torch);
    let wall = blocks.0.with_property(standing, "facing", "north").unwrap();
    assert_eq!(
        [standing, wall].map(|id| blocks.0.emissions().level(id)),
        [14, 14]
    );
    assert_eq!(
        [standing, wall].map(|id| blocks.0.support(id)),
        [
            Some((Face::Down, SupportType::Center)),
            Some((Face::South, SupportType::Full))
        ]
    );
    assert_eq!(blocks.0.block(slots[1]).name.to_string(), "horizon:fence");
    assert_eq!(
        blocks.0.block(slots[5]).name.to_string(),
        "horizon:fence_gate"
    );
    assert_eq!(app.world().resource::<Hotbar>().0.len(), 9);
    // Placement may replace water and tall grass.
    let replaceable = blocks.0.tag(&"horizon:replaceable".parse().unwrap());
    let replaceable = replaceable.expect("replaceable tag");
    for name in ["water", "tall_grass"] {
        let state = blocks
            .0
            .default_state(blocks.0.block_by_name(name).unwrap());
        assert!(blocks.0.has_tag(state, replaceable), "{name}");
    }
    assert_eq!(
        app.world().resource::<Generator>().0.config().seed,
        serde_json::from_str::<WorldgenConfig>(PACK_SETTINGS)
            .unwrap()
            .seed
    );
    let textures = app.world().resource::<BlockTextures>().clone();
    let image = app
        .world()
        .resource::<Assets<Image>>()
        .get(&textures.array)
        .unwrap();
    // 43 still block PNGs, 10 destroy stages, 3 composites, 32 water frames, the lit furnace
    // front's two frames, 5 item sprites and 5 tool part textures; the entity chest atlas is
    // only a composite source.
    let layers = image.texture_descriptor.size.depth_or_array_layers;
    assert_eq!(layers, 102);
    // One `[frames, frame_ms]` pair of u32 per layer.
    let animations = app
        .world()
        .resource::<Assets<ShaderBuffer>>()
        .get(&textures.animations)
        .unwrap();
    assert!(matches!(
        animations.data,
        ShaderBufferData::Initialized { buffer_size, .. } if buffer_size == u64::from(layers) * 8
    ));
}

/// Natural ground cover can be targeted and replaced without obstructing movement or chest placement.
#[test]
fn shipped_meadow_plants_are_selectable_replaceable_cutouts() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    let cover = registry
        .tag(&"horizon:ground_cover".parse().unwrap())
        .expect("ground cover tag");
    let replaceable = registry
        .tag(&"horizon:replaceable".parse().unwrap())
        .unwrap();
    for (name, height) in [
        ("short_grass", 12_u8),
        ("tall_grass", 16),
        ("seed_grass", 16),
        ("fern", 16),
        ("reed", 16),
        ("poppy", 12),
        ("meadow_clover", 8),
        ("meadow_yarrow", 12),
        ("meadow_tussock", 16),
    ] {
        let kind = registry
            .block_by_name(name)
            .expect("registered meadow plant");
        let id = registry.default_state(kind);
        let state = registry.state(id);
        assert!(
            registry.has_tag(id, cover) && registry.has_tag(id, replaceable),
            "{name}"
        );
        assert!(registry.needs_support(id), "{name} can float");
        assert_eq!(state.layer, voxel_block::Layer::Cutout);
        assert!(
            state.collision.is_empty() && !state.selection.is_empty(),
            "{name}"
        );
        assert_eq!(registry.block(kind).hardness, voxel_block::Hardness::ZERO);
        let top = state
            .selection
            .iter()
            .map(|bounds| bounds.max.y)
            .fold(0., f32::max);
        assert!(
            (top - f32::from(height) / 16.).abs() < 0.001,
            "{name}: {top}"
        );
        // Weighted plants expose more than one baked silhouette on this fixed transect.
        if matches!(name, "short_grass" | "tall_grass" | "meadow_clover") {
            let mut textures = std::collections::BTreeSet::new();
            for x in -16..16 {
                state.for_each_face_group(IVec3::new(x, 50, -1), |faces| {
                    textures.extend(
                        faces.iter().map(|face| face.texture.base_layer),
                    );
                });
            }
            assert!(textures.len() >= 2, "{name} repeats the same silhouette");
        }
    }
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    assert!(!registry.has_tag(water, cover));
}

/// Grass, its plants, leaves and water take biome colors on their tinted faces, birch
/// leaves keep the vanilla fixed birch color, reeds keep their painted colors, and the shipped worldgen gives every biome its
/// colors.
#[test]
fn shipped_vegetation_and_water_follow_biome_colors() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    for (name, biome) in [
        ("grass", BiomeTint::Grass),
        ("short_grass", BiomeTint::Grass),
        ("tall_grass", BiomeTint::Grass),
        ("fern", BiomeTint::Grass),
        ("meadow_tussock", BiomeTint::Grass),
        ("leaves", BiomeTint::Foliage),
        ("water", BiomeTint::Water),
    ] {
        let state = registry.state(
            registry.default_state(registry.block_by_name(name).unwrap()),
        );
        let mut biomes = std::collections::BTreeSet::new();
        state.for_each_face_group(IVec3::ZERO, |faces| {
            biomes.extend(
                faces.iter().map(|face| {
                    registry.paint(face.paint).biome.map(|b| b as u8)
                }),
            );
        });
        assert!(biomes.contains(&Some(biome as u8)), "{name}: {biomes:?}");
    }
    // Every birch leaf face, and at least one, keeps the vanilla birch color.
    let birch = registry.block_by_name("birch_leaves").unwrap();
    let mut paints = std::collections::BTreeSet::new();
    registry
        .state(registry.default_state(birch))
        .for_each_face_group(IVec3::ZERO, |faces| {
            paints.extend(faces.iter().map(|face| {
                let paint = registry.paint(face.paint);
                (paint.tint, paint.biome.map(|b| b as u8))
            }));
        });
    assert_eq!(paints, [([128, 167, 85], None)].into());
    let palette = app
        .world()
        .resource::<Generator>()
        .0
        .config()
        .biome_colors
        .clone();
    assert!(
        palette.is_some_and(|p| p.plains != p.desert && p.forest != p.snowy)
    );
}

/// The shipped stone pickaxe, axe and shovel cover vanilla blocks of their kind at stone
/// speed. Only stone, ore, the furnace and snow need a tool to drop: vanilla hardness gives a bare hand the
/// slow no-drop time on them, the usual time elsewhere, and the right tool a quarter of the
/// harvesting time. Ores yield stackable coal and raw iron; other blocks drop themselves.
#[test]
fn shipped_tools_cover_their_blocks_and_mine_like_vanilla() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let blocks = &app.world().resource::<Blocks>().0;
    let items = &app.world().resource::<Items>().0;
    let tools = ["pickaxe", "axe", "shovel"].map(|tool_kind| {
        let item = shipped(items, &format!("stone_{tool_kind}"));
        let tool = items
            .get(item)
            .unwrap()
            .tool
            .expect("stone tools are tools");
        assert!((tool.speed - 4.0).abs() < f64::EPSILON, "{tool_kind}");
        assert_eq!(
            item.max_damage(),
            Some(131),
            "{tool_kind} wears like vanilla"
        );
        (tool_kind, tool)
    });
    // Every block kind of the pack; kind 0 is air.
    let kinds = || (1..=u16::MAX).take(blocks.block_count().saturating_sub(1));
    let covered = tools.map(|(tool_kind, tool)| {
        let mut names: Vec<_> = kinds()
            .filter(|&kind| {
                blocks.has_tag(blocks.default_state(kind), tool.blocks)
            })
            .map(|kind| blocks.block(kind).name.path())
            .collect();
        names.sort_unstable();
        (tool_kind, names)
    });
    assert_eq!(
        covered,
        [
            (
                "pickaxe",
                vec![
                    "coal_ore",
                    "cobblestone",
                    "furnace",
                    "iron_ore",
                    "stone",
                    "stone_slab"
                ]
            ),
            (
                "axe",
                vec![
                    "birch_log",
                    "carved_log",
                    "chest",
                    "crafting_table",
                    "fence",
                    "fence_gate",
                    "log",
                    "planks"
                ]
            ),
            (
                "shovel",
                vec!["dirt", "grass", "gravel", "sand", "snow", "snowy_grass"]
            ),
        ]
    );
    let mut needed: Vec<_> = kinds()
        .map(|kind| blocks.block(kind))
        .filter(|def| def.requires_tool)
        .map(|def| def.name.path())
        .collect();
    needed.sort_unstable();
    assert_eq!(
        needed,
        [
            "coal_ore",
            "cobblestone",
            "furnace",
            "iron_ore",
            "snow",
            "stone",
            "stone_slab"
        ]
    );
    // Wooden tools, like vanilla `incorrect_for_wooden_tool`, mine only iron ore without
    // harvesting it.
    for tool_kind in ["pickaxe", "axe", "shovel"] {
        let item = shipped(items, &format!("wooden_{tool_kind}"));
        let incorrect = items
            .get(item)
            .unwrap()
            .tool
            .and_then(|tool| tool.incorrect)
            .expect("wooden tools have a tier");
        let mut too_hard: Vec<_> = kinds()
            .filter(|&kind| {
                blocks.has_tag(blocks.default_state(kind), incorrect)
            })
            .map(|kind| blocks.block(kind).name.path())
            .collect();
        too_hard.sort_unstable();
        assert_eq!(too_hard, ["iron_ore"], "{tool_kind}");
    }
    for (name, bare, tooled, drop) in [
        ("stone", 7.5, 0.5625, "cobblestone"),
        ("cobblestone", 10.0, 0.75, "cobblestone"),
        ("stone_slab", 10.0, 0.75, "stone_slab"),
        ("coal_ore", 15.0, 1.125, "coal"),
        ("iron_ore", 15.0, 1.125, "raw_iron"),
        ("log", 3.0, 0.75, "log"),
        ("chest", 3.75, 0.9375, "chest"),
        ("crafting_table", 3.75, 0.9375, "crafting_table"),
        ("dirt", 0.75, 0.1875, "dirt"),
        ("gravel", 0.9, 0.225, "gravel"),
        ("snow", 1.0, 0.075, "snow"),
    ] {
        let kind = blocks.block_by_name(name).unwrap();
        let item = items.block_drop(kind).unwrap();
        let def = items.get(item).unwrap();
        assert_eq!(def.name.path(), drop, "{name}");
        assert_eq!((item.max_stack_size(), def.tool), (64, None), "{name}");
        // The tool whose tag holds the block, as mining picks it.
        let (tool_kind, tool) = tools
            .iter()
            .find(|(_, tool)| {
                blocks.has_tag(blocks.default_state(kind), tool.blocks)
            })
            .expect("every timed block has a tool");
        let block = blocks.block(kind);
        let seconds = [
            block.hardness.duration(1.0, !block.requires_tool),
            block.hardness.duration(tool.speed, true),
        ]
        .map(|duration| duration.as_secs_f64());
        // Hardness is stored as f32, so 0.6 and 0.2 land a few nanoseconds off.
        assert!(
            (seconds[0] - bare).abs() < 1e-6
                && (seconds[1] - tooled).abs() < 1e-6,
            "{name}: expected {bare}s by hand and {tooled}s with the {tool_kind}, got {seconds:?}"
        );
    }
}

/// The GPU paint palette mirrors the registry: default white first, the fence tint present.
#[test]
fn paint_palette_buffer_matches_registry() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let count = app.world().resource::<Blocks>().0.paints().len();
    let textures = app.world().resource::<BlockTextures>().clone();
    let buffer = app
        .world()
        .resource::<Assets<ShaderBuffer>>()
        .get(&textures.paints)
        .unwrap();
    let ShaderBufferData::Initialized { data, .. } = &buffer.data else {
        panic!("palette buffer is uninitialized");
    };
    let entries: Vec<u32> = data
        .as_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b))
        .collect();
    assert_eq!(entries.len(), count);
    assert_eq!(entries[0], 0x01FF_FFFF);
    assert!(entries.contains(&0x01BE_D3E0), "fence tint missing");
}

/// A launch seed replaces only the seed when compiling the pack's generator.
#[test]
fn loads_worldgen_with_the_requested_seed() {
    let mut app = app_for("../../assets");
    app.insert_resource(WorldSeed(-42));
    run_until_settled(&mut app);
    let mut expected: WorldgenConfig =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    expected.seed = -42;
    assert_eq!(app.world().resource::<Generator>().0.config(), &expected);
}

/// All four placements show the latch on a single front quad and collide only with the inset box.
#[test]
fn chest_has_six_faces_and_its_textured_front_faces_the_player() {
    use std::collections::HashMap;
    use voxel_block::{Aabb, Face};

    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    let chest = registry.block_by_name("horizon:chest").unwrap();
    let body = Aabb {
        min: Vec3::new(1., 0., 1.) / 16.,
        max: Vec3::new(15., 14., 15.) / 16.,
    };
    // The inventory icon uses the default south-facing variant.
    assert_eq!(
        registry.property(registry.default_state(chest), "facing"),
        Some("south")
    );
    for (look, facing) in [
        (IVec3::NEG_Z, "south"),
        (IVec3::X, "west"),
        (IVec3::Z, "north"),
        (IVec3::NEG_X, "east"),
    ] {
        let id = registry.placement_state(chest, Face::Up, look.as_vec3());
        assert_eq!(registry.property(id, "facing"), Some(facing));
        assert!(registry.is_chest(id));
        let state = registry.state(id);
        let mut faces = HashMap::new();
        state.for_each_face_group(IVec3::ZERO, |group| {
            for face in group {
                assert!(
                    faces
                        .insert(face.normal.as_ivec3(), face.texture)
                        .is_none(),
                    "duplicate quad in the {facing} chest"
                );
            }
        });
        assert_eq!(faces.len(), 6);
        let side = faces[&look];
        for dir in Face::HORIZONTAL {
            assert_eq!(
                faces[&dir.normal()] != side,
                dir.normal() == -look,
                "only the face toward the player should carry the latch"
            );
        }
        assert_eq!(state.selection, [body]);
        assert_eq!(state.collision, [body]);
    }
}

/// Inventory images retain each wood model's silhouette and the pack's actual texels.
#[test]
fn inventory_icons_show_models_and_textures_from_the_pack() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let registry = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let icons = world.resource::<ItemIcons>();
    let images = world.resource::<Assets<Image>>();
    let pixels = |block| {
        let item = items.block_item(block).expect("block item");
        images
            .get(icons.get(item).expect("cached block icon"))
            .unwrap()
            .data
            .as_deref()
            .unwrap()
            .as_chunks::<4>()
            .0
    };
    assert!(icons.get(Item::new(0, 64)).is_none());
    assert!(icons.get(Item::new(u16::MAX, 64)).is_none());
    // A stale handle whose number exists but whose slot limit differs has no icon, like the
    // registry, so the HUD never shows another item's image.
    let stone = registry.block_by_name("stone").unwrap();
    assert!(icons.get(Item::new(stone, 1)).is_none());
    for block in 1..registry.block_count() {
        assert!(
            pixels(u16::try_from(block).unwrap())
                .iter()
                .any(|p| p[3] != 0)
        );
    }
    let named = |name| pixels(registry.block_by_name(name).unwrap());
    let mask = |name| {
        named(name)
            .iter()
            .map(|pixel| pixel[3] != 0)
            .collect::<Vec<_>>()
    };
    let [fence, gate, planks] = ["fence", "fence_gate", "planks"].map(mask);
    assert_ne!(fence, gate);
    assert_ne!(fence, planks);
    assert_ne!(gate, planks);
    assert_eq!(planks, mask("stone"), "full cubes share a silhouette");
    let colors: std::collections::HashSet<_> =
        named("planks").iter().filter(|p| p[3] != 0).collect();
    assert!(
        colors.len() > 3,
        "each lit cube face must retain the wood grain"
    );
    assert_ne!(named("planks"), named("stone"));
    assert!(named("water").iter().all(|p| p[3] <= 64));
}

/// Legacy stone tools keep their shared pose; every hafted flint tool also has a
/// three-dimensional model, a hand pose and a visible inventory icon.
#[test]
fn stone_and_flint_tools_load_as_unplaceable_single_items() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let icons = world.resource::<ItemIcons>();
    let images = world.resource::<Assets<Image>>();
    let mut stone_poses = Vec::new();
    for name in [
        "stone_pickaxe",
        "stone_axe",
        "stone_shovel",
        "flint_axe",
        "flint_pickaxe",
        "flint_shovel",
        "flint_knife",
        "flint_hoe",
    ] {
        let tool = shipped(items, name);
        let def = items.get(tool).unwrap();
        assert_eq!((tool.max_stack_size(), def.block), (1, None), "{name}");
        assert_eq!(def.model.layer, Layer::Cutout, "{name}");
        // Five or more boxes of six faces each: haft, head parts and lashing.
        assert!(
            def.model.sprite.is_none() && def.model.faces.len() >= 30,
            "{name}"
        );
        assert_ne!(
            def.model.display.gui,
            DisplayTransform::default(),
            "{name}"
        );
        assert_ne!(
            def.model.display.third_person,
            DisplayTransform::default(),
            "{name}"
        );
        if name.starts_with("stone_") {
            stone_poses.push(def.model.display);
        }
        let icon = images.get(icons.get(tool).unwrap()).unwrap();
        assert_eq!(icon.size(), UVec2::splat(64), "{name}");
        assert!(
            icon.data.as_ref().unwrap().chunks(4).any(|p| p[3] != 0),
            "{name} icon draws the model"
        );
    }
    assert!(stone_poses.windows(2).all(|pair| pair[0] == pair[1]));
    let stone = blocks.block_by_name("horizon:stone").unwrap();
    let item = items.block_item(stone).unwrap();
    assert_eq!((item.id(), item.max_stack_size()), (stone, 64));
}

/// The bark texture's vertical grain follows each branch segment at its original texel density.
#[test]
fn fallen_branch_bark_runs_along_both_long_sides() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let blocks = &app.world().resource::<Blocks>().0;
    let branch =
        blocks.default_state(blocks.block_by_name("fallen_branch").unwrap());
    let bark = app
        .world()
        .resource::<BlockTextures>()
        .table
        .get(&"horizon:block/trunk_side".parse().unwrap())
        .expect("shipped bark");
    let mut sides = 0;
    blocks
        .state(branch)
        .for_each_face_group(IVec3::ZERO, |faces| {
            for face in faces {
                // On vertical bark faces the bottom edge runs along the branch.
                if face.texture == bark && face.normal.y.abs() < 0.001 {
                    let length = face.corners[0].distance(face.corners[1]);
                    let uv = face.uvs[1] - face.uvs[0];
                    assert!(
                        uv.x.abs() < 0.001
                            && (uv.y.abs() - length).abs() < 0.001
                    );
                    sides += 1;
                }
            }
        });
    assert_eq!(sides, 6);
}

/// The shipped branch's three wooden segments outline their own rotated edges, each visible
/// edge once, never the twelve pick boxes; a plain cube draws its selection boxes instead.
#[test]
fn fallen_branch_outlines_each_visible_edge_once() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let blocks = &app.world().resource::<Blocks>().0;
    let state = |name| {
        blocks.state(blocks.default_state(blocks.block_by_name(name).unwrap()))
    };
    let branch = state("fallen_branch");
    let mut edges = Vec::new();
    assert!(branch.for_each_model_outline_edge(IVec3::ZERO, 0., |a, b| {
        edges.push((a, b));
    }));
    assert_eq!(edges.len(), 36);
    branch.for_each_face_group(IVec3::ZERO, |faces| {
        for face in faces {
            for (a, b) in
                face.corners.iter().zip(face.corners.iter().cycle().skip(1))
            {
                let lines = edges
                    .iter()
                    .filter(|(p, q)| (p == a && q == b) || (p == b && q == a))
                    .count();
                assert_eq!(lines, 1, "edge {a} to {b}");
            }
        }
    });
    assert!(!state("stone").for_each_model_outline_edge(
        IVec3::ZERO,
        0.,
        |_, _| panic!("stone uses its selection boxes")
    ));
}

/// Loose finds keep their supporting ground and drop a usable item. Stones can be set back
/// down and held in the fist, while a gathered branch becomes an ordinary crafting stick.
#[test]
fn loose_ground_finds_load() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let replaceable = blocks
        .tag(&"horizon:replaceable".parse().unwrap())
        .expect("shipped replaceable tag");
    for (name, pickup) in [
        ("rock", "rock"),
        ("flint", "flint"),
        ("fallen_branch", "stick"),
    ] {
        let block = blocks
            .block_by_name(&format!("horizon:{name}"))
            .unwrap_or_else(|| panic!("shipped {name}"));
        let state = blocks.default_state(block);
        assert!(blocks.is_loose(state), "{name}");
        assert!(blocks.needs_support(state), "{name}");
        assert!(!blocks.has_tag(state, replaceable), "{name}");
        let shape = blocks.state(state);
        assert!(
            !shape.selection.is_empty() && shape.collision.is_empty(),
            "{name}"
        );
        let item = shipped(items, pickup);
        assert_eq!(items.block_drop(block), Some(item), "{name}");
        assert_eq!(item.max_stack_size(), 64, "{name}");
        let def = items.get(item).unwrap();
        assert_eq!(def.block, (name == pickup).then_some(block), "{pickup}");
        if def.block.is_some() {
            assert_eq!(
                def.model.display.third_person.scale,
                Vec3::splat(0.35),
                "{name}"
            );
        }
    }
}

/// Flint knaps into five parts, each named in both languages and modelled after the outline
/// its recipe keeps.
#[test]
fn shipped_knapping_recipes_load() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let items = &world.resource::<Items>().0;
    let recipes = world.resource::<voxel_assets::KnappingRecipes>();
    let translations = world.resource::<Translations>();
    let icons = world.resource::<ItemIcons>();
    let images = world.resource::<Assets<Image>>();
    let flint = shipped(items, "flint");
    assert_eq!(recipes.0.len(), 5);
    assert_eq!(recipes.for_hands(flint, flint).count(), 5);
    for recipe in &recipes.0 {
        let def = items.get(recipe.result.item).unwrap();
        for locale in ["en_us", "zh_cn"] {
            let name = translations.item_name(locale, def);
            assert!(!name.starts_with("item."), "{} in {locale}", def.name);
        }
        assert!(def.model.faces.len() >= 6, "{}", def.name);
        let icon = images.get(icons.get(recipe.result.item).unwrap()).unwrap();
        assert!(
            icon.data.as_ref().unwrap().chunks(4).any(|p| p[3] != 0),
            "{} icon",
            def.name
        );
    }
}

/// Every knapped part fits a stick in the player's grid. Mining tools retain their stone
/// tier, while the knife and hoe are carried as individual items until they get actions.
#[test]
fn knapped_heads_haft_into_working_tools_in_the_inventory() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let items = &world.resource::<Items>().0;
    let recipes = &world.resource::<Recipes>().0;
    let item = |name: &str| {
        let id = format!("horizon:{name}").parse().unwrap();
        items.by_name(&id).unwrap()
    };
    let stick = Some(ItemStack::new(item("stick"), 1));
    for (part, name, counterpart) in [
        ("flint_axe_head", "flint_axe", Some("stone_axe")),
        ("flint_pickaxe_head", "flint_pickaxe", Some("stone_pickaxe")),
        ("flint_shovel_head", "flint_shovel", Some("stone_shovel")),
        ("flint_knife_blade", "flint_knife", None),
        ("flint_hoe_head", "flint_hoe", None),
    ] {
        let head = Some(ItemStack::new(item(part), 1));
        let grid = [head, None, None, stick];
        let result = recipes
            .craft(&grid, 2)
            .unwrap_or_else(|| panic!("no hafting recipe for {part}"));
        assert_eq!(recipes.craft(&[None, stick, head, None], 2), Some(result));
        assert_eq!(recipes.craft(&[head, None, None, None], 2), None);
        let def = items.get(result.item).unwrap();
        assert_eq!(def.name.path(), name);
        assert_eq!(result.count, 1);
        assert_eq!(result.item.max_stack_size(), 1);
        // The stone tools' block coverage is checked against the full content pack.
        let stone = counterpart.map(item);
        assert_eq!(
            def.tool,
            stone.and_then(|id| items.get(id).unwrap().tool),
            "{name} mining rules"
        );
        assert_eq!(
            result.item.max_damage(),
            stone.and_then(Item::max_damage),
            "{name} durability"
        );
    }
}

/// The shipped recipes take a log to planks in the 2×2 grid, planks to sticks, and both to a
/// wooden pickaxe that wears like vanilla, only in the 3×3 grid.
#[test]
fn shipped_recipes_craft_smelt_and_burn_like_vanilla() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let items = &world.resource::<Items>().0;
    let recipes = &world.resource::<Recipes>().0;
    assert_eq!(recipes.len(), 26);
    let one = |name: &str| Some(ItemStack::new(shipped(items, name), 1));
    let craft = |grid: &[Option<ItemStack>], width| {
        recipes.craft(grid, width).map(|stack| {
            (
                items.get(stack.item).unwrap().name.path().to_owned(),
                stack.count,
            )
        })
    };
    assert_eq!(
        craft(&[None, one("birch_log"), None, None], 2),
        Some(("planks".into(), 4))
    );
    assert_eq!(
        craft(&[one("planks"), None, one("planks"), None], 2),
        Some(("stick".into(), 4))
    );
    // The workbench still makes wooden and iron tools, while flint heads replace
    // the three former cobblestone-and-stick recipes.
    for (tool, pattern) in [
        ("pickaxe", ["XXX", " # ", " # "]),
        ("axe", ["XX ", "X# ", " # "]),
        ("shovel", [" X ", " # ", " # "]),
    ] {
        for (material, tier) in [
            ("planks", Some("wooden")),
            ("iron_ingot", Some("iron")),
            ("cobblestone", None),
        ] {
            let grid: Vec<_> = pattern
                .into_iter()
                .flat_map(str::bytes)
                .map(|cell| match cell {
                    b'X' => one(material),
                    b'#' => one("stick"),
                    _ => None,
                })
                .collect();
            assert_eq!(
                craft(&grid, 3),
                tier.map(|tier| (format!("{tier}_{tool}"), 1)),
                "{material} {tool}"
            );
        }
    }
    let stone = [one("stone"); 3];
    assert_eq!(craft(&stone, 3), Some(("stone_slab".into(), 6)));
    for fuel in ["coal", "charcoal"] {
        assert_eq!(
            craft(&[one(fuel), None, one("stick"), None], 2),
            Some(("torch".into(), 4)),
            "{fuel}"
        );
    }
    let wooden = one("wooden_pickaxe").unwrap().item;
    assert_eq!(wooden.max_damage(), Some(59));
    let tool = items.get(wooden).unwrap().tool.unwrap();
    assert!((tool.speed - 2.0).abs() < f64::EPSILON);

    // The furnace still takes cobblestone.
    let ring = |name: &str| {
        let mut grid = [one(name); 9];
        if let Some(center) = grid.get_mut(4) {
            *center = None;
        }
        grid
    };
    assert_eq!(craft(&ring("cobblestone"), 3), Some(("furnace".into(), 1)));
    assert_eq!(craft(&ring("stone"), 3), None);
    let smelted = |name: &str| {
        recipes.smelting(one(name).unwrap()).map(|recipe| {
            let result = recipe.result();
            (
                items.get(result.item).unwrap().name.path().to_owned(),
                recipe.cooking_time(),
            )
        })
    };
    assert_eq!(smelted("raw_iron"), Some(("iron_ingot".into(), 200)));
    assert_eq!(smelted("birch_log"), Some(("charcoal".into(), 200)));
    assert_eq!(smelted("sand"), Some(("glass".into(), 200)));
    assert_eq!(smelted("cobblestone"), Some(("stone".into(), 200)));
    assert_eq!(smelted("stone"), None);
    let burns = |name: &str| recipes.burn_time(one(name).unwrap().item);
    assert_eq!(
        [
            "coal",
            "charcoal",
            "log",
            "planks",
            "chest",
            "wooden_axe",
            "stick",
            "stone"
        ]
        .map(burns),
        [
            Some(1600),
            Some(1600),
            Some(300),
            Some(300),
            Some(300),
            Some(200),
            Some(100),
            None
        ]
    );
    let iron = one("iron_pickaxe").unwrap().item;
    assert_eq!(iron.max_damage(), Some(250));
    let tool = items.get(iron).unwrap().tool.unwrap();
    assert!((tool.speed - 6.0).abs() < f64::EPSILON);
}

/// Both shipped languages translate the same keys, including every item, and are selectable.
#[test]
fn shipped_languages_name_every_item_in_english_and_chinese() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let lang = world.resource::<Translations>();
    let parse = |text: &str| -> std::collections::BTreeMap<String, String> {
        serde_json::from_str(text).unwrap()
    };
    let english = parse(include_str!(
        "../../../assets/content/assets/horizon/lang/en_us.json"
    ));
    let chinese = parse(include_str!(
        "../../../assets/content/assets/horizon/lang/zh_cn.json"
    ));
    assert!(english.keys().eq(chinese.keys()));
    for def in world.resource::<Items>().0.iter() {
        let name = lang.item_name("zh_cn", def);
        assert!(chinese.values().any(|text| *text == name), "{}", def.name);
        assert_ne!(lang.item_name("en_us", def), name, "{}", def.name);
    }
    assert_eq!(
        lang.languages().collect::<Vec<_>>(),
        [("en_us", "English"), ("zh_cn", "简体中文")]
    );
}

/// Pins the shipped world's block names and property values independently of registry IDs.
#[test]
fn watershed_generation_reproduces_the_reference_chunks() {
    use std::fmt::Write;
    use voxel_block::BlockId;
    use voxel_chunk::{Chunk, ChunkPos, LocalPos};
    use voxel_worldgen::{GeneratorVersion, TerrainGenerator};

    let mut app = app_for("../../assets");
    app.insert_resource(WorldSeed(20_261_128));
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    let serial = &app.world().resource::<Generator>().0;
    assert_eq!(serial.config().generator_version, GeneratorVersion::V2);
    let keys: Vec<_> = (0..registry.state_count())
        .map(|i| {
            let id = BlockId(u16::try_from(i).unwrap());
            let def = registry.block_of(id);
            let mut key = def.name.to_string();
            for (name, _) in &def.properties {
                write!(
                    key,
                    "[{name}={}]",
                    registry.property(id, name).unwrap()
                )
                .unwrap();
            }
            key.push('\0');
            key
        })
        .collect();
    let ground_cover = registry
        .tag(&"horizon:ground_cover".parse().unwrap())
        .unwrap();
    // Hash semantic keys so adding a block to the registry cannot change the fingerprints by itself.
    let digest = |chunk: &Chunk, include_plants: bool| {
        (0..Chunk::VOLUME).fold(0xcbf2_9ce4_8422_2325u64, |hash, i| {
            let id = chunk.get(LocalPos::from_index(i).unwrap());
            // Loose stones and branches decorate the surface like plants.
            let decoration =
                registry.has_tag(id, ground_cover) || registry.is_loose(id);
            let id = if !include_plants && decoration {
                BlockId::AIR
            } else {
                id
            };
            keys[usize::from(id.0)].bytes().fold(hash, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            })
        })
    };
    let positions = [
        IVec3::new(0, -1, 0),
        IVec3::new(-1, 1, -1),
        IVec3::new(1, 1, -1),
        IVec3::new(0, 2, 0),
    ]
    .map(ChunkPos);
    let chunks = positions.map(|pos| serial.generate(pos));
    // Preserve the original watershed fingerprints beneath the ground cover.
    assert_eq!(
        chunks.each_ref().map(|chunk| digest(chunk, false)),
        [
            0xa36d_6362_57d1_6bbc,
            0x1042_59ad_88c0_3e90,
            0x5306_e4d7_f5c4_e59a,
            0x692f_2dd0_dfd9_2325
        ]
    );
    let fingerprints = chunks.each_ref().map(|chunk| digest(chunk, true));
    assert_eq!(
        fingerprints,
        [
            0xa36d_6362_57d1_6bbc,
            0x6b96_23b9_3642_597f,
            0xf93c_12ed_1d2e_f011,
            0x692f_2dd0_dfd9_2325
        ]
    );
    // Packs that omit the optional meadow still generate their original plants and pickups.
    let mut previous = serial.config().clone();
    previous.habitats.as_mut().expect("shipped habitats").meadow = None;
    let previous = TerrainGenerator::new(previous, registry).unwrap();
    assert_eq!(
        positions.map(|pos| digest(&previous.generate(pos), true)),
        [
            0xa36d_6362_57d1_6bbc,
            0x603b_cb15_ec4d_b6f0,
            0x345c_1a4f_3aa7_ab90,
            0x692f_2dd0_dfd9_2325
        ]
    );
    let parallel =
        &TerrainGenerator::new(serial.config().clone(), registry).unwrap();
    std::thread::scope(|scope| {
        let jobs: Vec<_> = positions
            .iter()
            .rev()
            .map(|&pos| scope.spawn(move || parallel.generate(pos)))
            .collect();
        for (job, expected) in jobs.into_iter().zip(fingerprints.iter().rev()) {
            assert_eq!(digest(&job.join().unwrap(), true), *expected);
        }
    });
}

/// Low and flowering clover and yarrow still present a silhouette to the far cutout pass.
#[test]
fn meadow_flowers_keep_coverage_in_the_two_texel_mip() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let textures = world.resource::<BlockTextures>();
    let array = world
        .resource::<Assets<Image>>()
        .get(&textures.array)
        .expect("shipped block texture array");
    let bytes = array.data.as_deref().unwrap();
    let stride = bytes.len()
        / array.texture_descriptor.size.depth_or_array_layers as usize;
    for name in ["meadow_clover", "meadow_clover_bloom", "meadow_yarrow"] {
        let texture = textures
            .table
            .get(&format!("horizon:block/{name}").parse().unwrap())
            .unwrap();
        // Layer-major tails end in four RGBA8 texels at 2x2, then one at 1x1.
        let end = (usize::from(texture.base_layer) + 1) * stride;
        let far = &bytes[end - 20..end - 4];
        assert_eq!(
            far.as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[3] >= 128)
                .count(),
            1,
            "{name} should cover about one quarter of a distant quad"
        );
    }
}

/// Each shipped water frame and its mips retain enough transparency to see the bed.
#[test]
fn animated_water_stays_translucent_at_every_mip_level() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let registry = &world.resource::<Blocks>().0;
    let water = registry
        .default_state(registry.block_by_name("water").expect("water block"));
    let mut base = None;
    registry
        .state(water)
        .for_each_face_group(IVec3::ZERO, |faces| {
            base = faces
                .first()
                .map(|face| usize::from(face.texture.base_layer));
        });
    let base = base.expect("water surface texture");
    let array = world
        .resource::<Assets<Image>>()
        .get(&world.resource::<BlockTextures>().array)
        .expect("block texture array");
    let data = array.data.as_deref().expect("packed RGBA");
    let layer_bytes = data.len()
        / array.texture_descriptor.size.depth_or_array_layers as usize;
    let frames = data
        .get(base * layer_bytes..(base + 8) * layer_bytes)
        .expect("eight packed water frames");
    assert!(
        frames
            .iter()
            .skip(3)
            .step_by(4)
            .all(|a| (1..=64).contains(a)),
        "water must remain visible and let the bed show through"
    );

    // Flowing water samples a doubled 64-pixel, 32-frame strip from its own array, like vanilla's.
    let def = registry.block_of(water);
    assert!((0..16).all(|level| {
        registry.state(voxel_block::BlockId(water.0 + level)).fluid
            == voxel_block::FluidLevel::try_from(level as u8).ok()
    }));
    let flow = def.flow_texture.expect("water flows with its own texture");
    let fluid = world
        .resource::<Assets<Image>>()
        .get(&world.resource::<BlockTextures>().fluid_array)
        .expect("fluid texture array");
    assert_eq!(fluid.width(), 64);
    assert_eq!(fluid.texture_descriptor.size.depth_or_array_layers, 32);
    let data = fluid.data.as_deref().expect("packed RGBA");
    let layer_bytes = data.len() / 32;
    let frames = data
        .get(usize::from(flow.base_layer) * layer_bytes..)
        .expect("flow frames");
    assert!(
        frames
            .iter()
            .skip(3)
            .step_by(4)
            .all(|a| (1..=64).contains(a)),
        "flowing water is as translucent as still water"
    );
}

/// The shipped models and behaviors agree on gate direction and keep open gates targetable.
#[test]
fn fence_and_gate_geometry_matches_their_connected_states() {
    use voxel_block::{Aabb, BlockId, Face};

    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    let default_id =
        |name| registry.default_state(registry.block_by_name(name).unwrap());
    let fence = default_id("fence");
    let gate = default_id("fence_gate");
    let stone = default_id("stone");
    let bounds = |lo: [f32; 3], hi: [f32; 3]| Aabb {
        min: Vec3::from_array(lo) / 16.,
        max: Vec3::from_array(hi) / 16.,
    };
    let post = bounds([6., 0., 6.], [10., 24., 10.]);
    assert_eq!(registry.state(fence).collision, [post]);
    // The post has two weighted grain directions. Both must occur across a chunk
    // boundary and a second sample at the same cell must use the identical vertices.
    let grain_corner = |x| {
        let mut corner = None;
        registry.state(fence).for_each_face_group(
            IVec3::new(x, 31, 10),
            |faces| {
                corner = faces
                    .iter()
                    .find(|face| face.normal == Vec3::Y)
                    .map(|face| face.corners[0]);
            },
        );
        corner.expect("standalone post has a top face")
    };
    let mut directions = Vec::new();
    for x in -32..64 {
        let corner = grain_corner(x);
        assert_eq!(grain_corner(x), corner);
        if !directions.contains(&corner) {
            directions.push(corner);
        }
    }
    assert_eq!(directions.len(), 2);
    assert_eq!(
        registry.state(fence).selection,
        [bounds([6., 0., 6.], [10., 16., 10.])]
    );
    for (side, property, axis, low) in [
        (Face::North, "north", 2, true),
        (Face::East, "east", 0, false),
        (Face::South, "south", 2, false),
        (Face::West, "west", 0, true),
    ] {
        let arm = registry.connected_state(fence, |face| {
            Some(if face == side { stone } else { BlockId::AIR })
        });
        assert_eq!(registry.property(arm, property), Some("true"));
        let state = registry.state(arm);
        let edge = if low { 0. } else { 1. };
        // Both visible rails reach the adjacent cell, while movement sees one full-height arm.
        assert_eq!(state.selection.len(), 3);
        for rail in &state.selection[1..] {
            let end = if low { rail.min } else { rail.max };
            assert!((end[axis] - edge).abs() < 1e-6);
        }
        for b in &state.collision {
            assert_eq!(b.min.y, 0.);
            assert_eq!(b.max.y, 1.5);
        }
        for x in 0..16 {
            for z in 0..16 {
                let probe =
                    Vec3::new(x as f32 + 0.5, 23.5, z as f32 + 0.5) / 16.;
                let inside = state.collision.iter().any(|b| {
                    probe.cmpge(b.min).all() && probe.cmplt(b.max).all()
                });
                let central_x = (6..10).contains(&x);
                let central_z = (6..10).contains(&z);
                let extends = match side {
                    Face::North => central_x && z < 6,
                    Face::East => central_z && x >= 10,
                    Face::South => central_x && z >= 10,
                    Face::West => central_z && x < 6,
                    _ => false,
                };
                assert_eq!(
                    inside,
                    (central_x && central_z) || extends,
                    "{side:?} {probe:?}"
                );
            }
        }
    }
    for facing in ["north", "east", "south", "west"] {
        let closed = registry.with_property(gate, "facing", facing).unwrap();
        let open = registry.toggled(closed).unwrap();
        let along_x = matches!(facing, "north" | "south");
        let barrier = if along_x {
            bounds([0., 0., 6.], [16., 24., 10.])
        } else {
            bounds([6., 0., 0.], [10., 24., 16.])
        };
        assert_eq!(registry.state(closed).collision, [barrier]);
        assert!(registry.state(open).collision.is_empty());
        assert_eq!(registry.toggled(open), Some(closed));
        let selection = &registry.state(open).selection;
        // Posts remain targetable from either end; folded leaves extend beyond the post plane.
        for edge in [1., 15.] {
            let point = if along_x {
                Vec3::new(edge, 8., 8.)
            } else {
                Vec3::new(8., 8., edge)
            };
            assert!(selection.iter().any(|b| (point / 16.).cmpge(b.min).all()
                && (point / 16.).cmple(b.max).all()));
        }
        let depth = if along_x { 2 } else { 0 };
        assert!(
            selection
                .iter()
                .any(|b| b.min[depth] < 0.25 || b.max[depth] > 0.75)
        );
        assert!(
            selection
                .iter()
                .all(|b| !b.intersects(&bounds([4., 0., 4.], [12., 16., 12.])))
        );
        for state in [closed, open] {
            let linked = registry.connected_state(fence, |_| Some(state));
            assert_eq!(
                registry.property(linked, "east"),
                Some(if along_x { "true" } else { "false" })
            );
            assert_eq!(
                registry.property(linked, "north"),
                Some(if along_x { "false" } else { "true" })
            );
        }
    }
}

#[test]
fn broken_content_exits_with_error() {
    let mut app = app_for("tests/fixtures/broken");
    run_until_settled(&mut app);
    assert!(matches!(app.should_exit(), Some(AppExit::Error(_))));
    let failure = app.world().resource::<ContentFailure>();
    assert_eq!(
        failure.0,
        "`horizon:granite`: texture `horizon:block/granite` not found"
    );
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::Loading
    );
}

/// Readme and note files inside a pack are ignored.
#[test]
fn notes_files_in_pack_are_ignored() {
    let mut app = app_for("tests/fixtures/notes");
    run_until_settled(&mut app);
    assert_eq!(
        app.world()
            .get_resource::<ContentFailure>()
            .map(|f| f.0.clone()),
        None
    );
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
}
