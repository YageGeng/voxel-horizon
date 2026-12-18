//! Loads content folders headlessly and checks the resulting resources.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

use bevy::asset::AssetPlugin;
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::{ShaderBuffer, ShaderBufferData};
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    BlockTextures, Blocks, ContentFailure, ContentRules, Hotbar, ItemIcons,
    ItemRegistry, Items, Recipes, SoundBank, Tool, Translations,
    VoxelAssetsPlugin, WorldgenSettings,
};
use voxel_block::{
    Aabb, BakedFace, BiomeTint, BlockDef, BlockId, BlockRegistry, BlockState,
    DisplayTransform, Face, Hardness, IngredientFile, Layer, RecipeFile,
    ResourceLocation, SupportType, TagEntry, TagFile,
};
use voxel_core::GameState;
use voxel_inventory::{Item, ItemStack};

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

/// Load the same headless content pack for registry, drop and recipe assertions.
fn shipped_rules() -> ContentRules {
    ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("load the shipped content rules")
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

/// The approved rock and host lists are independent of the generator and the pack.
#[derive(serde::Deserialize)]
struct Geology {
    rocks: Vec<String>,
    hosts: BTreeMap<String, Vec<String>>,
    metals: Vec<String>,
}

impl Geology {
    /// Share the art contract's manifest without deriving expectations from shipped data.
    fn manifest() -> Self {
        serde_json::from_str(include_str!("fixtures/geology.json"))
            .expect("geology test manifest")
    }

    /// Expand the expected block kinds and their single harvested item, regardless of host.
    fn drops(&self) -> BTreeMap<String, String> {
        let mut drops = BTreeMap::new();
        for rock in &self.rocks {
            drops.insert(format!("{rock}_raw"), format!("{rock}_cobble"));
            for suffix in ["cobble", "bricks", "gravel"] {
                let name = format!("{rock}_{suffix}");
                drops.insert(name.clone(), name);
            }
            drops.insert(format!("loose_{rock}"), format!("{rock}_pebble"));
        }
        for mineral in self.hosts.keys() {
            drops.insert(format!("ore_{mineral}"), format!("raw_{mineral}"));
        }
        for metal in &self.metals {
            let nugget = format!("{metal}_nugget");
            drops.insert(format!("ground_{nugget}"), nugget);
        }
        drops
    }

    /// Enumerate only the new, non-placeable materials, excluding automatic block items.
    fn materials(&self) -> impl Iterator<Item = String> {
        self.hosts
            .keys()
            .map(|m| format!("raw_{m}"))
            .chain(self.metals.iter().map(|m| format!("{m}_nugget")))
            .chain(self.rocks.iter().map(|r| format!("{r}_pebble")))
    }

    /// Expand the two approved vocabularies so a swapped or mistranslated label fails by ID.
    fn labels(&self) -> BTreeMap<String, [String; 2]> {
        let mut labels = BTreeMap::new();
        for (en, zh) in [
            ("Limestone", "石灰岩"),
            ("Shale", "页岩"),
            ("Sandstone", "砂岩"),
            ("Slate", "板岩"),
            ("Marble", "大理岩"),
            ("Gneiss", "片麻岩"),
            ("Granite", "花岗岩"),
            ("Basalt", "玄武岩"),
            ("Andesite", "安山岩"),
        ] {
            let r = en.to_ascii_lowercase();
            labels.insert(
                format!("{r}_raw"),
                [format!("Raw {en}"), format!("{zh}原石")],
            );
            labels.insert(
                format!("loose_{r}"),
                [format!("Loose {en}"), format!("{zh}散石")],
            );
            for (suffix, english, chinese) in [
                ("cobble", "Cobblestone", "圆石"),
                ("bricks", "Bricks", "石砖"),
                ("gravel", "Gravel", "砂砾"),
                ("pebble", "Pebble", "石子"),
            ] {
                labels.insert(
                    format!("{r}_{suffix}"),
                    [format!("{en} {english}"), format!("{zh}{chinese}")],
                );
            }
        }
        for (en, zh) in [
            ("Native Copper", "自然铜"),
            ("Malachite", "孔雀石"),
            ("Cassiterite", "锡石"),
            ("Bismuthinite", "辉铋矿"),
            ("Sphalerite", "闪锌矿"),
            ("Native Gold", "自然金"),
            ("Native Silver", "自然银"),
            ("Hematite", "赤铁矿"),
            ("Magnetite", "磁铁矿"),
            ("Limonite", "褐铁矿"),
            ("Lignite", "褐煤"),
            ("Bituminous Coal", "烟煤"),
            ("Graphite", "石墨"),
            ("Sulfur", "硫磺"),
            ("Cinnabar", "辰砂"),
            ("Saltpeter", "硝石"),
            ("Sylvite", "钾盐"),
            ("Borax", "硼砂"),
            ("Halite", "岩盐"),
            ("Lapis Lazuli", "青金石"),
            ("Diamond", "金刚石"),
            ("Emerald", "祖母绿"),
        ] {
            let m = en.to_ascii_lowercase().replace(' ', "_");
            // Only collapse adjacent copies of the ore suffix. Raw minerals keep the full name.
            let stem = zh.trim_end_matches('矿');
            labels.insert(
                format!("ore_{m}"),
                [format!("{en} Ore"), format!("{stem}矿石")],
            );
            labels.insert(
                format!("raw_{m}"),
                [format!("Raw {en}"), format!("{zh}原矿")],
            );
            if self.metals.contains(&m) {
                labels.insert(
                    format!("{m}_nugget"),
                    [format!("{en} Nugget"), format!("{stem}矿粒")],
                );
                labels.insert(
                    format!("ground_{m}_nugget"),
                    [format!("Loose {en} Nugget"), format!("地表{stem}矿粒")],
                );
            }
        }
        labels
    }

    /// Verify the ordered host property and reject the entire complement of the host table.
    fn check_hosts(&self, blocks: &BlockRegistry, def: &BlockDef) -> usize {
        let name = def.name.path();
        let Some(mineral) = name.strip_prefix("ore_") else {
            assert!(def.properties.is_empty(), "{name}");
            assert_eq!(def.state_count, 1, "{name}");
            return 0;
        };
        let hosts = self.hosts.get(mineral).expect(name);
        assert_eq!(
            def.properties,
            [("host".to_owned(), hosts.clone())],
            "{name}"
        );
        assert_eq!(usize::from(def.state_count), hosts.len(), "{name}");
        // A missing selector must never silently fall back to the first host.
        for rock in &self.rocks {
            let full = format!("horizon:{name}[host={rock}]");
            let expected = hosts.iter().position(|r| r == rock).map(|i| {
                BlockId(
                    def.first_state.0 + u16::try_from(i).expect("host index"),
                )
            });
            assert_eq!(blocks.state_by_name(&full), expected, "{full}");
        }
        usize::from(def.state_count)
    }

    /// Each ground find must expose its visible cuboids, never a rotated hull or a box across a gap.
    fn check_ground_model(
        name: &str,
        nugget: bool,
        state: &BlockState,
        faces: &[BakedFace],
    ) {
        let (elements, remainder) = faces.as_chunks::<6>();
        let count = if nugget { 2..=3 } else { 1..=1 };
        assert!(
            remainder.is_empty() && count.contains(&elements.len()),
            "{name}"
        );
        assert_eq!(state.selection.len(), elements.len(), "{name}");
        let edge = |a: Vec3, b: Vec3| {
            [a.min(b), a.max(b)].map(|p| p.to_array().map(f32::to_bits))
        };
        let mut expected = BTreeSet::new();
        for (i, (sides, bounds)) in
            elements.iter().zip(&state.selection).enumerate()
        {
            // Every rendered vertex must be on a box corner. Matching only the
            // extrema would also accept a rotated element's empty corners.
            let mut corners = BTreeSet::new();
            for face in sides {
                for (a, b) in
                    face.corners.iter().zip(face.corners.iter().cycle().skip(1))
                {
                    assert!(
                        (a.cmpeq(bounds.min) | a.cmpeq(bounds.max)).all(),
                        "{name} {a}"
                    );
                    assert_eq!(
                        a.cmpne(*b).bitmask().count_ones(),
                        1,
                        "{name} diagonal edge"
                    );
                    corners.insert(a.to_array().map(f32::to_bits));
                    expected.insert(edge(*a, *b));
                }
            }
            assert_eq!(corners.len(), 8, "{name} incomplete cuboid");
            for other in state.selection.iter().take(i) {
                assert!(
                    bounds.max.cmplt(other.min).any()
                        || other.max.cmplt(bounds.min).any(),
                    "{name} has no gap between lumps"
                );
            }
        }
        // The client's model outline must draw all twelve unique edges of every individual box.
        let mut actual = BTreeSet::new();
        assert!(
            state.for_each_model_outline_edge(IVec3::ZERO, 0., |a, b| {
                assert!(actual.insert(edge(a, b)), "{name} duplicated edge");
            }),
            "{name} missing outline"
        );
        assert_eq!(actual.len(), 12 * elements.len(), "{name}");
        assert_eq!(actual, expected, "{name}");
    }

    /// Check automatic block items, their default models and each state's physical behavior.
    fn check_block(&self, world: &World, name: &str, drop: &str) -> usize {
        let blocks = &world.resource::<Blocks>().0;
        let items = &world.resource::<Items>().0;
        let kind = blocks
            .block_by_name(&format!("horizon:{name}"))
            .expect(name);
        let def = blocks.block(kind);
        let own = shipped(items, name);
        assert_eq!(items.block_item(kind), Some(own), "{name}");
        let item = items.get(own).expect(name);
        assert_eq!(
            item.block.expect(name).default_state(blocks),
            def.first_state
        );
        assert_eq!(own.max_stack_size(), 64, "{name}");
        assert!(item.tool.is_none() && item.model.sprite.is_none(), "{name}");
        let host_states = self.check_hosts(blocks, def);
        let ground = name.starts_with("ground_");
        let loose = name.strip_prefix("loose_");
        let small = ground || loose.is_some();
        for offset in 0..def.state_count {
            let id = BlockId(def.first_state.0 + offset);
            let state = blocks.state(id);
            let full = blocks.state_name(id);
            assert_eq!(blocks.state_by_name(&full), Some(id), "{full}");
            assert_eq!(
                items.block_drop(id),
                Some(shipped(items, drop)),
                "{full}"
            );
            assert_eq!(blocks.needs_support(id), small, "{full}");
            assert!(!blocks.waterloggable(id), "{full}");
            for tag in ["ground_cover", "replaceable"] {
                let key = tag.parse().expect("ground tag id");
                assert!(
                    !blocks.has_tag(id, blocks.tag(&key).expect(tag)),
                    "{full}"
                );
            }
            if small {
                assert!(!state.solid && state.collision.is_empty(), "{full}");
                assert_eq!(state.layer, Layer::Cutout, "{full}");
            } else {
                assert!(state.solid, "{full}");
                assert_eq!(state.layer, Layer::Opaque, "{full}");
                assert_eq!(state.collision, [Aabb::FULL], "{full}");
                assert_eq!(state.selection, [Aabb::FULL], "{full}");
            }

            let texture = if let Some(host) = blocks.property(id, "host") {
                format!("block/{name}_{host}")
            } else if let Some(rock) = loose {
                format!("block/{rock}_raw")
            } else if ground {
                format!("item/{drop}")
            } else {
                format!("block/{name}")
            };
            state.for_each_face_group(IVec3::ZERO, |faces| {
                // Derive the visible count independently from picking and outline geometry.
                if small {
                    Self::check_ground_model(&full, ground, state, faces);
                } else {
                    assert_eq!(faces.len(), 6, "{full}");
                    let corners = faces.iter().flat_map(|face| face.corners);
                    assert_eq!(
                        corners.clone().reduce(Vec3::min),
                        Some(Vec3::ZERO),
                        "{full}"
                    );
                    assert_eq!(
                        corners.reduce(Vec3::max),
                        Some(Vec3::ONE),
                        "{full}"
                    );
                }
                // Only the client assigns physical layers. Both loaders bake the same boxes.
                if let Some(textures) = world.get_resource::<BlockTextures>() {
                    let expected = textures
                        .table
                        .get(&texture.parse().expect("geology texture id"))
                        .expect(&texture);
                    assert!(
                        faces.iter().all(|f| f.texture == expected),
                        "{full}"
                    );
                }
                if offset == 0 {
                    assert_eq!(item.model.faces, faces, "{full} block item");
                }
            });
        }
        host_states
    }
}

/// Exercise each contract first through the server rules and then through full asset assembly.
fn check_both_packs(check: impl Fn(&World)) {
    let mut server = World::new();
    shipped_rules().insert(&mut server);
    check(&server);
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    assert_eq!(
        app.world().resource::<State<GameState>>().get(),
        &GameState::InGame
    );
    check(app.world());
}

/// Check every geology ID without counting unrelated sprite or seasonal variants.
#[test]
fn geology_catalog() {
    let geology = Geology::manifest();
    let drops = geology.drops();
    check_both_packs(|world| {
        let blocks = &world.resource::<Blocks>().0;
        let items = &world.resource::<Items>().0;
        let recipes = &world.resource::<Recipes>().0;
        let mut host_states = 0;
        let mut added_states = 0;
        let mut added_items = BTreeSet::new();
        for (name, drop) in &drops {
            host_states += geology.check_block(world, name, drop);
            let kind = blocks.block_by_name(name).unwrap();
            added_states += usize::from(blocks.block(kind).state_count);
            assert!(added_items.insert(shipped(items, name).id()));
        }
        assert!(
            blocks
                .state_by_name("horizon:ore_malachite[host=granite]")
                .is_none()
        );
        let mut independent_items = 0;
        for name in geology.materials() {
            let item = shipped(items, &name);
            let def = items.get(item).unwrap();
            assert!(added_items.insert(item.id()));
            independent_items += 1;
            assert_eq!(
                (item.max_stack_size(), item.max_damage()),
                (64, None),
                "{name}"
            );
            assert_eq!((def.block, def.tool), (None, None), "{name}");
            assert!(blocks.block_by_name(&name).is_none(), "{name}");
            assert!(def.model.sprite.is_some(), "{name}");
            assert_eq!(def.model.layer, Layer::Cutout, "{name}");
            if let Some(textures) = world.get_resource::<BlockTextures>() {
                let sprite = format!("item/{name}").parse().unwrap();
                assert_eq!(
                    def.model.sprite,
                    textures.table.get(&sprite),
                    "{name}"
                );
                assert!(def.model.faces.len() > 2, "{name}");
            }
        }
        assert_eq!(
            (blocks.block_count(), added_states, added_items.len()),
            (232, 106, 118)
        );
        assert_eq!(
            (host_states, independent_items, recipes.len()),
            (51, 41, 98)
        );

        // Server rules deliberately omit languages and icon pixels.
        if let Some(lang) = world.get_resource::<Translations>() {
            let icons = world.resource::<ItemIcons>();
            let images = world.resource::<Assets<Image>>();
            let expected = geology.labels();
            assert_eq!(expected.len(), added_items.len());
            for def in
                items.iter().filter(|d| added_items.contains(&d.item.id()))
            {
                let icon = images.get(icons.get(def.item).unwrap()).unwrap();
                assert!(
                    icon.data
                        .as_ref()
                        .unwrap()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[3] != 0),
                    "{}",
                    def.name
                );
                let labels = ["en_us", "zh_cn"]
                    .map(|locale| lang.item_name(locale, def));
                assert_eq!(labels, expected[def.name.path()], "{}", def.name);
            }
        }
    });
}

/// A limited adapter receives all the same layer-major mip chains as an unrestricted one.
#[test]
fn stock_pack_keeps_every_layer() {
    use bevy::asset::RenderAssetUsages;
    use bevy::image::{ImageSampler, ImageType};
    use voxel_assets::TexturePages;

    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let textures = app.world().resource::<BlockTextures>();
    let images = app.world().resource::<Assets<Image>>();
    let image = images.get(&textures.array).unwrap();
    assert_eq!(textures.extra(), &textures.array);
    assert_eq!(textures.layer_animations.len(), 400);
    let full = TexturePages::split(image.clone(), 4096, 8192).unwrap();
    let limited = TexturePages::split(image.clone(), 256, 8192).unwrap();
    let counts = |pages: &TexturePages| {
        std::iter::once(&pages.first)
            .chain(&pages.rest)
            .map(|page| page.texture_descriptor.size.depth_or_array_layers)
            .collect::<Vec<_>>()
    };
    let layer_counts = counts(&limited);
    let full_counts = counts(&full);
    assert_eq!(layer_counts, [256, 144]);
    assert_eq!(full_counts, [400]);
    let data = full.first.data.unwrap();
    let stride = data.len() / 400;
    let restored = [
        limited.first.data.unwrap(),
        limited.rest.unwrap().data.unwrap(),
    ]
    .concat();
    for (i, layer) in data.chunks_exact(stride).enumerate() {
        let mut offset = 0;
        for edge in [32, 16, 8, 4, 2, 1] {
            let end = offset + edge * edge * 4;
            assert_eq!(
                &restored[i * stride + offset..i * stride + end],
                &layer[offset..end],
                "layer {i}, edge {edge}"
            );
            offset = end;
        }
        assert_eq!(offset, stride);
    }
    let leaves = textures
        .table
        .0
        .iter()
        .filter(|(id, _)| id.path().ends_with("_leaves"))
        .map(|(_, texture)| texture.base_layer)
        .collect::<BTreeSet<_>>();
    assert_eq!(leaves.len(), 17);
    assert!(
        !leaves.contains(
            &textures
                .table
                .get(&"block/canopy".parse().unwrap())
                .unwrap()
                .base_layer
        )
    );
    assert!(
        !textures
            .table
            .0
            .keys()
            .any(|id| id.path().starts_with("ore_overlay/"))
    );
    let pixels = |name: String| {
        let texture = textures.table.get(&name.parse().unwrap()).expect(&name);
        let start = usize::from(texture.base_layer) * stride;
        restored[start..start + 32 * 32 * 4].as_chunks::<4>().0
    };
    for (mineral, hosts) in Geology::manifest().hosts {
        // Decode the actual source mask, independently of the generated composite.
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content/assets/horizon/textures/ore_overlay")
            .join(format!("{mineral}.png"));
        let mask = Image::from_buffer(
            &std::fs::read(path).unwrap(),
            ImageType::Extension("png"),
            CompressedImageFormats::empty(),
            true,
            ImageSampler::nearest(),
            RenderAssetUsages::MAIN_WORLD,
        )
        .unwrap()
        .data
        .unwrap();
        for host in hosts {
            let rock = pixels(format!("block/{host}_raw"));
            let ore = pixels(format!("block/ore_{mineral}_{host}"));
            let mut transparent = 0;
            for (i, rgba) in mask.as_chunks::<4>().0.iter().enumerate() {
                // A fully opaque overlay replaces the rock, and the composite stays solid.
                assert_eq!(ore[i][3], 255, "{mineral} in {host} at {i}");
                if rgba[3] == 0 {
                    assert_eq!(ore[i], rock[i], "{mineral} in {host} at {i}");
                    transparent += 1;
                } else if rgba[3] == 255 {
                    assert_eq!(ore[i], *rgba, "{mineral} in {host} at {i}");
                }
            }
            assert!(transparent > 0 && ore != rock, "{mineral} in {host}");
        }
    }
}

/// Verify both harvest eligibility and speed for every host and every ground find.
#[test]
fn geology_tool_matrix() {
    let drops = Geology::manifest().drops();
    check_both_packs(|world| {
        let blocks = &world.resource::<Blocks>().0;
        let items = &world.resource::<Items>().0;
        let tool =
            |name| items.get(shipped(items, name)).unwrap().tool.unwrap();
        let [wood, stone, iron, axe, shovel] = [
            "wooden_pickaxe",
            "stone_pickaxe",
            "iron_pickaxe",
            "stone_axe",
            "stone_shovel",
        ]
        .map(tool);
        let tag = |name: &str| blocks.tag(&name.parse().unwrap()).expect(name);
        assert_eq!(wood.incorrect, Some(tag("incorrect_for_wooden_tool")));
        assert_eq!(stone.incorrect, Some(tag("incorrect_for_stone_tool")));
        assert_eq!(iron.incorrect, None);
        for name in drops.keys() {
            let kind = blocks.block_by_name(name).expect(name);
            let def = blocks.block(kind);
            let ore = name.starts_with("ore_");
            let gem = matches!(name.as_str(), "ore_diamond" | "ore_emerald");
            let gravel = name.ends_with("_gravel");
            let small =
                name.starts_with("ground_") || name.starts_with("loose_");
            let needs_pick = !gravel && !small;
            let hardness = Hardness::try_from(if ore {
                3.0
            } else if small {
                0.0
            } else if gravel {
                0.6
            } else if name.ends_with("_cobble") {
                2.0
            } else {
                1.5
            })
            .unwrap();
            assert_eq!(def.hardness, hardness, "{name}");
            assert_eq!(def.requires_tool, needs_pick, "{name}");
            for offset in 0..def.state_count {
                let id = BlockId(def.first_state.0 + offset);
                let full = blocks.state_name(id);
                for (key, member) in [
                    ("mineable/pickaxe", needs_pick),
                    ("mineable/shovel", gravel),
                    ("mineable/axe", false),
                    ("needs_stone_tool", ore && !gem),
                    ("needs_iron_tool", gem),
                    ("incorrect_for_wooden_tool", ore),
                    ("incorrect_for_stone_tool", gem),
                ] {
                    assert_eq!(
                        blocks.has_tag(id, tag(key)),
                        member,
                        "{full} {key}"
                    );
                }
                // An under-tier pick still mines at pick speed but grants no drop.
                for (held, speed, harvest) in [
                    (None, 1., !needs_pick),
                    (Some(axe), 1., !needs_pick),
                    (Some(shovel), if gravel { 4. } else { 1. }, !needs_pick),
                    (Some(wood), if needs_pick { 2. } else { 1. }, !ore),
                    (Some(stone), if needs_pick { 4. } else { 1. }, !gem),
                    (Some(iron), if needs_pick { 6. } else { 1. }, true),
                ] {
                    let expected = if small {
                        Duration::ZERO
                    } else {
                        hardness.duration(speed, harvest)
                    };
                    assert_eq!(
                        Tool::breaking(blocks, id, held),
                        (expected, harvest),
                        "{full} {held:?}"
                    );
                }
            }
        }
    });
}

/// Inspect each recipe slot, including nested item tags that a one-cell crafting probe misses.
fn recipe_materials(
    data: &Path,
) -> Result<BTreeSet<ResourceLocation>, Box<dyn std::error::Error>> {
    let mut used = BTreeSet::new();
    let mut pending = Vec::new();
    for entry in std::fs::read_dir(data.join("recipe"))? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let recipe: RecipeFile = serde_json::from_slice(&std::fs::read(path)?)?;
        let (inputs, output) = match recipe {
            RecipeFile::Shaped { key, result, .. } => {
                (key.into_values().collect(), result.id)
            },
            RecipeFile::Shapeless {
                ingredients,
                result,
            } => (ingredients, result.id),
            RecipeFile::Smelting {
                ingredient, result, ..
            } => (vec![ingredient], result.id),
        };
        used.insert(output);
        for input in inputs {
            match input {
                IngredientFile::One(name) => pending.push(name),
                IngredientFile::AnyOf(names) => pending.extend(names),
            }
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(name) = pending.pop() {
        let Some(tag) = name.strip_prefix('#') else {
            used.insert(name.parse()?);
            continue;
        };
        let tag: ResourceLocation = tag.parse()?;
        if seen.insert(tag.clone()) {
            let path = data.join(format!("tags/item/{}.json", tag.path()));
            let file: TagFile = serde_json::from_slice(&std::fs::read(path)?)?;
            for value in file.values {
                let TagEntry::Id(id) = value else {
                    return Err(
                        format!("unsupported tag entry in {tag}").into()
                    );
                };
                pending.push(id);
            }
        }
    }
    Ok(used)
}

/// Mixed cobbles work in tools and furnaces, while each brick recipe requires a single rock.
#[test]
fn geology_recipes() {
    let geology = Geology::manifest();
    let data = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/content/data/horizon");
    let used = recipe_materials(&data).expect("shipped recipe materials");
    // The tool-material alias is currently unused. Inspect the actual references as well
    // as exercising the recipes so all three consumers continue to share one exact tag.
    let source = |path: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(data.join(path)).expect(path))
            .expect(path)
    };
    let mut expected = vec!["horizon:cobblestone".to_owned()];
    expected
        .extend(geology.rocks.iter().map(|r| format!("horizon:{r}_cobble")));
    let tag = source("tags/item/cobblestones.json");
    let mut actual: Vec<String> =
        serde_json::from_value(tag["values"].clone()).unwrap();
    expected.sort_unstable();
    actual.sort_unstable();
    assert_eq!(actual, expected);
    for alias in ["stone_crafting_materials", "stone_tool_materials"] {
        assert_eq!(
            source(&format!("tags/item/{alias}.json"))["values"],
            serde_json::json!(["#horizon:cobblestones"]),
            "{alias}"
        );
    }
    assert_eq!(
        source("recipe/stone.json")["ingredient"],
        "#horizon:cobblestones"
    );
    check_both_packs(|world| {
        let items = &world.resource::<Items>().0;
        let recipes = &world.resource::<Recipes>().0;
        assert_eq!(recipes.len(), 98);
        let one = |name: &str| ItemStack::new(shipped(items, name), 1);
        let mut cobbles = vec![one("cobblestone")];
        for rock in &geology.rocks {
            let cobble = one(&format!("{rock}_cobble"));
            let bricks = shipped(items, &format!("{rock}_bricks"));
            assert_eq!(
                recipes.craft(&[Some(cobble); 4], 2),
                Some(ItemStack::new(bricks, 4)),
                "{rock}"
            );
            cobbles.push(cobble);
        }
        assert_eq!(recipes.craft(&[Some(one("cobblestone")); 4], 2), None);
        for (i, &cobble) in cobbles.iter().enumerate() {
            let smelt = recipes.smelting(cobble).unwrap();
            assert_eq!(smelt.result(), one("stone"));
            assert_eq!(smelt.cooking_time(), 200);
            for &other in &cobbles[..i] {
                let mixed =
                    [Some(cobble), Some(other), Some(other), Some(cobble)];
                assert_eq!(recipes.craft(&mixed, 2), None, "{mixed:?}");
            }
            // Rotate the first cobble so every species also gets the shovel's single slot.
            for (output, pattern) in [
                ("stone_pickaxe", ["XXX", " # ", " # "]),
                ("stone_axe", ["XX ", "X# ", " # "]),
                ("stone_shovel", [" X ", " # ", " # "]),
                ("furnace", ["XXX", "X X", "XXX"]),
            ] {
                let mut stones = cobbles.iter().cycle().skip(i);
                let grid: Vec<_> = pattern
                    .into_iter()
                    .flat_map(str::bytes)
                    .map(|cell| match cell {
                        b'X' => stones.next().copied(),
                        b'#' => Some(one("stick")),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    recipes.craft(&grid, 3),
                    Some(one(output)),
                    "{output} {i}"
                );
            }
        }
        for name in geology.materials() {
            let stack = one(&name);
            assert!(
                !used.contains(&items.get(stack.item).unwrap().name),
                "{name}"
            );
            assert_eq!(recipes.smelting(stack), None, "{name}");
            assert_eq!(recipes.burn_time(stack.item), None, "{name}");
        }
        assert_eq!(recipes.burn_time(shipped(items, "oak_log")), Some(300));
    });
}

/// Both load paths publish identical gameplay rules for the shipped pack.
#[test]
fn rules_match_the_full_asset_load() {
    let mut client = app_for("../../assets");
    run_until_settled(&mut client);
    assert_eq!(
        client.world().resource::<State<GameState>>().get(),
        &GameState::InGame
    );
    let client = client.world();

    let mut headless = World::new();
    // Exercise insertion separately from the shared headless loader.
    shipped_rules().insert(&mut headless);
    assert!(!headless.contains_resource::<AssetServer>());
    assert!(!headless.contains_resource::<Assets<Image>>());
    assert!(!headless.contains_resource::<Assets<ShaderBuffer>>());
    assert!(!headless.contains_resource::<Assets<AudioSource>>());

    let client_blocks = &client.resource::<Blocks>().0;
    let rules_blocks = &headless.resource::<Blocks>().0;
    assert_eq!(rules_blocks.state_count(), client_blocks.state_count());
    for index in 0..client_blocks.state_count() {
        let id = BlockId(u16::try_from(index).unwrap());
        let name = client_blocks.state_name(id);
        let (expected, actual) =
            (client_blocks.state(id), rules_blocks.state(id));
        assert_eq!(rules_blocks.state_name(id), name);
        assert_eq!(actual.collision, expected.collision, "{name} collision");
        assert_eq!(actual.selection, expected.selection, "{name} selection");
    }

    let client_items = &client.resource::<Items>().0;
    let rules_items = &headless.resource::<Items>().0;
    // A client and a headless server must agree even with asynchronous file loading.
    let gameplay = |world: &World| {
        world
            .resource::<voxel_assets::GameplayHash>()
            .for_world(world.resource::<WorldgenSettings>())
    };
    assert_eq!(gameplay(client), gameplay(&headless));
    let digest = |blocks: &voxel_block::BlockRegistry, items: &ItemRegistry| {
        voxel_protocol::ContentDigest::from_registry(
            blocks,
            items.iter().map(|entry| entry.name.to_string()),
        )
    };
    assert_eq!(
        digest(client_blocks, client_items),
        digest(rules_blocks, rules_items)
    );
    assert_eq!(rules_items.iter().count(), client_items.iter().count());
    for (actual, expected) in rules_items.iter().zip(client_items.iter()) {
        assert_eq!(actual.name, expected.name);
        assert_eq!(actual.item, expected.item, "{}", expected.name);
        assert_eq!(actual.block, expected.block, "{}", expected.name);
        assert_eq!(actual.tool, expected.tool, "{}", expected.name);
        assert_eq!(rules_items.by_name(&actual.name), Some(expected.item));
    }
    assert_eq!(rules_blocks.block_count(), client_blocks.block_count());
    for index in 0..client_blocks.block_count() {
        let id = u16::try_from(index).unwrap();
        // The headless server and client must agree for non-default sprites too.
        let block = client_blocks.block(id);
        for offset in 0..block.state_count {
            let state = BlockId(block.first_state.0 + offset);
            assert_eq!(
                rules_items.block_drop(state),
                client_items.block_drop(state)
            );
        }
        assert_eq!(rules_items.block_item(id), client_items.block_item(id));
    }
    assert_eq!(
        headless.resource::<Recipes>().0,
        client.resource::<Recipes>().0
    );
    assert_eq!(
        headless.resource::<Hotbar>().0,
        client.resource::<Hotbar>().0
    );
    assert_eq!(
        headless.resource::<WorldgenSettings>().0,
        client.resource::<WorldgenSettings>().0
    );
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
        "horizon:ambient.rain",
        // Every water layer must resolve in the same pack as the weather loops.
        "horizon:ambient.river",
        "horizon:ambient.stream",
        "horizon:ambient.thunder",
        "horizon:ambient.waterfall",
        "horizon:ambient.wind",
        "horizon:music.dusk",
    ] {
        let variant = sounds.select(&name.parse().unwrap()).expect(name);
        assert!(sources.contains(variant.clip.handle().id()), "{name}");
    }
    let blocks = app.world().resource::<Blocks>();
    assert!(blocks.0.block_by_name("gravel").is_some());
    // Geology contributes 77 kinds on top of the bark and foliage families.
    assert_eq!(blocks.0.block_count(), 232);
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
    assert_eq!(
        blocks.0.block(slots[1]).name.to_string(),
        "horizon:oak_fence"
    );
    assert_eq!(
        blocks.0.block(slots[5]).name.to_string(),
        "horizon:oak_fence_gate"
    );
    assert_eq!(app.world().resource::<Hotbar>().0.len(), 9);
    // Open water is never replaced. Only explicitly waterloggable volumes may share it.
    let replaceable = blocks.0.tag(&"horizon:replaceable".parse().unwrap());
    let replaceable = replaceable.expect("replaceable tag");
    for (name, allowed) in [("water", false), ("tall_grass", true)] {
        let state = blocks
            .0
            .default_state(blocks.0.block_by_name(name).unwrap());
        assert_eq!(blocks.0.has_tag(state, replaceable), allowed, "{name}");
    }
    let water = blocks.0.state_by_name("water").unwrap();
    let mut marked = 0;
    for index in 0..blocks.0.state_count() {
        let id = BlockId(index as u16);
        if blocks.0.accepts_waterlogged(water, id) {
            marked += 1;
            assert!(blocks.0.state(id).plant.is_some());
        }
    }
    assert_eq!(marked, 14);
    assert!(
        blocks
            .0
            .waterloggable(blocks.0.state_by_name("reed").unwrap())
    );
    assert_eq!(
        app.world().resource::<WorldgenSettings>().0.as_ref(),
        PACK_SETTINGS
    );
    let textures = app.world().resource::<BlockTextures>().clone();
    let image = app
        .world()
        .resource::<Assets<Image>>()
        .get(&textures.array)
        .unwrap();
    // Check the physical array against actual animation strips and composites.
    // Adding a non-plant texture must not force a change to this test.
    let expected_layers: u32 = textures
        .table
        .0
        .values()
        .map(|entry| {
            textures.layer_animations[usize::from(entry.base_layer)][0]
        })
        .sum();
    let layers = image.texture_descriptor.size.depth_or_array_layers;
    // Legacy sprite textures still cover the base species only. Seasonal
    // placement forms draw from the separate volume atlas.
    let family = blocks
        .0
        .block(blocks.0.block_by_name("veloren_flora").unwrap());
    let projections = family.sprite_variants().unwrap().len();
    let icons = textures
        .table
        .0
        .keys()
        .filter(|id| id.path().starts_with("block/plant_"))
        .count();
    assert_eq!(icons, projections);
    assert_eq!(layers, expected_layers);
    let atlas = app
        .world()
        .resource::<Assets<Image>>()
        .get(textures.plants.as_ref().expect("independent plant atlas"))
        .unwrap();
    assert_eq!(atlas.height() as usize, blocks.0.plant_shapes().len());
    assert_eq!(
        atlas.texture_descriptor.format,
        bevy::render::render_resource::TextureFormat::Rgba8Unorm
    );
    assert!(!textures.table.0.keys().any(|id| id.path() == "plant_atlas"));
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
    for name in [
        "short_grass",
        "tall_grass",
        "seed_grass",
        "fern",
        "reed",
        "poppy",
        "meadow_clover",
        "meadow_yarrow",
        "meadow_tussock",
    ] {
        let kind = registry
            .block_by_name(name)
            .expect("registered meadow plant");
        let id = registry.default_state(kind);
        let state = registry.state(id);
        let plant =
            state.plant.unwrap_or_else(|| panic!("no plant for {name}"));
        // The reed and wheat palettes are fixed. All other ground cover uses
        // the same live leaf mask regardless of how it was placed.
        let uses_grass = !matches!(name, "reed" | "seed_grass");
        assert_eq!(
            plant.tint,
            uses_grass.then_some(BiomeTint::Grass),
            "leaf pigment for {name}"
        );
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
        let [envelope] = state.selection.as_slice() else {
            panic!("{name} selection")
        };
        // Query the live pose, including snowy and negative-coordinate cases.
        let mut variations = std::collections::BTreeSet::new();
        for snowy in [false, true] {
            for x in -32..32 {
                let cell = IVec3::new(x, 50, -1);
                let [bounds] = registry.selection_at(state, cell, || snowy)
                else {
                    panic!("{name} missing specimen");
                };
                assert!(envelope.min.cmple(bounds.min).all());
                assert!(envelope.max.cmpge(bounds.max).all());
                let pose = plant.variants(|| snowy).pose(cell);
                let shape =
                    registry.plant_shapes().nth(usize::from(pose.row)).unwrap();
                let height =
                    f32::from(shape[4]) / voxel_block::plant::layout::UNITS;
                assert!((bounds.max.y - height).abs() < 1e-5, "{name} {cell}");
                variations.insert((pose.row, pose.turn));
            }
        }
        assert!(variations.len() > 1, "{name} repeats the same pose");
        match name {
            "short_grass" | "meadow_clover" => assert!(envelope.max.y < 0.5),
            "reed" => assert!(envelope.max.y > 1.0),
            _ => {},
        }
    }
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    assert!(!registry.has_tag(water, cover));
}

/// Both authored snow and the regional generator's own palette select frosted
/// flowers and grasses. Warm soil must leave the normal model selected.
#[test]
fn ground_cover_recognizes_the_shipping_snow_blocks() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    for name in ["veloren_snow", "veloren_art_snow", "snow", "snowy_grass"] {
        let id = registry.default_state(registry.block_by_name(name).unwrap());
        assert!(registry.state(id).snow_cover, "{name}");
    }
    let grass = registry.block_by_name("veloren_grass").unwrap();
    assert!(!registry.state(registry.default_state(grass)).snow_cover);
}

/// Terrain and plants use biome swatches while tree leaves retain their own base color.
#[test]
fn shipped_vegetation_and_water_follow_biome_colors() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    for (name, biome) in [
        // Only cubes with turf use the soil edge. Plant volumes use plain grass.
        ("grass", BiomeTint::Turf),
        ("veloren_grass", BiomeTint::Turf),
        ("short_grass", BiomeTint::Grass),
        ("tall_grass", BiomeTint::Grass),
        ("fern", BiomeTint::Grass),
        ("meadow_tussock", BiomeTint::Grass),
        ("oak_leaves", BiomeTint::Foliage),
        ("water", BiomeTint::Water),
    ] {
        let state = registry.state(
            registry.default_state(registry.block_by_name(name).unwrap()),
        );
        if let Some(plant) = state.plant {
            assert_eq!(plant.tint, Some(biome), "{name} terrain pigment");
        }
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
    // Every birch leaf face carries both the species swatch and the foliage channel.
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
    assert_eq!(
        paints,
        [([162, 191, 67], Some(BiomeTint::Foliage as u8))].into()
    );
}

/// Verify harvest requirements and mining times for the shipped stone tools.
/// Snow is collectible by hand both before and after placement. Shovels speed up digging.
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
    // Expand the actual tags over the whole registry so unexpected members also fail.
    let members = |tag| {
        kinds()
            .filter(|&kind| blocks.has_tag(blocks.default_state(kind), tag))
            .map(|kind| blocks.block(kind).name.path())
            .collect::<BTreeSet<_>>()
    };
    let covered =
        tools.map(|(tool_kind, tool)| (tool_kind, members(tool.blocks)));
    // Every species contributes five axe-mined blocks, including bark wood.
    let settings: serde_json::Value =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    let mut timber = vec![
        String::from("carved_log"),
        "chest".into(),
        "crafting_table".into(),
    ];
    for species in settings["blocks"]["woodland"].as_object().unwrap().keys() {
        for kind in ["fence", "fence_gate", "log", "planks", "wood"] {
            timber.push(format!("{species}_{kind}"));
        }
    }
    // The same 49 new kinds require and benefit from a pick. Only gravel is shovel-mined.
    let mut pickaxe = BTreeSet::from([
        "brown_terracotta",
        "coal_ore",
        "cobblestone",
        "furnace",
        "iron_ore",
        "mossy_cobblestone",
        "orange_terracotta",
        "red_terracotta",
        "stone",
        "stone_slab",
        "veloren_coal",
        "veloren_glowing_rock",
        "veloren_glowing_weak_rock",
        "veloren_ice",
        "veloren_iron",
        "veloren_misc",
        "veloren_rock",
        "veloren_weak_rock",
        "weathered_stone_bricks",
        "white_terracotta",
        "yellow_terracotta",
    ]);
    let mut shovel = BTreeSet::from([
        "dirt",
        "grass",
        "gravel",
        "sand",
        "snow",
        "snowy_grass",
        "veloren_art_snow",
        "veloren_earth",
        "veloren_grass",
        "veloren_sand",
        "veloren_snow",
    ]);
    let geology = Geology::manifest().drops();
    let mut too_hard = BTreeSet::from(["iron_ore", "veloren_iron"]);
    for name in geology.keys().map(String::as_str) {
        if name.starts_with("ore_") {
            too_hard.insert(name);
            pickaxe.insert(name);
        } else if name.ends_with("_gravel") {
            shovel.insert(name);
        } else if !name.starts_with("loose_") && !name.starts_with("ground_") {
            pickaxe.insert(name);
        }
    }
    let needed = kinds()
        .map(|kind| blocks.block(kind))
        .filter(|def| def.requires_tool)
        .map(|def| def.name.path())
        .collect::<BTreeSet<_>>();
    assert_eq!(needed, pickaxe);
    assert_eq!(
        covered,
        [
            ("pickaxe", pickaxe),
            ("axe", timber.iter().map(String::as_str).collect()),
            ("shovel", shovel),
        ]
    );

    // The remaining wood exclusions are exactly the two legacy irons and twenty ores.
    let gems = BTreeSet::from(["ore_diamond", "ore_emerald"]);
    let tag =
        |key: &str| members(blocks.tag(&key.parse().unwrap()).expect(key));
    assert_eq!(tag("needs_iron_tool"), gems);
    assert_eq!(tag("incorrect_for_stone_tool"), gems);
    assert_eq!(
        tag("needs_stone_tool"),
        too_hard.difference(&gems).copied().collect()
    );
    for tool_kind in ["pickaxe", "axe", "shovel"] {
        let item = shipped(items, &format!("wooden_{tool_kind}"));
        let incorrect = items
            .get(item)
            .unwrap()
            .tool
            .and_then(|tool| tool.incorrect)
            .expect("wooden tools have a tier");
        assert_eq!(members(incorrect), too_hard, "{tool_kind}");
    }
    for (name, bare, tooled, drop) in [
        ("stone", 7.5, 0.5625, "cobblestone"),
        ("cobblestone", 10.0, 0.75, "cobblestone"),
        ("mossy_cobblestone", 10.0, 0.75, "mossy_cobblestone"),
        (
            "weathered_stone_bricks",
            7.5,
            0.5625,
            "weathered_stone_bricks",
        ),
        ("stone_slab", 10.0, 0.75, "stone_slab"),
        ("coal_ore", 15.0, 1.125, "coal"),
        ("iron_ore", 15.0, 1.125, "raw_iron"),
        // Source deposits occupy air cells but still yield the crafting materials.
        ("veloren_iron", 15.0, 1.125, "raw_iron"),
        ("veloren_coal", 15.0, 1.125, "coal"),
        ("oak_log", 3.0, 0.75, "oak_log"),
        ("oak_wood", 3.0, 0.75, "oak_wood"),
        ("chest", 3.75, 0.9375, "chest"),
        ("crafting_table", 3.75, 0.9375, "crafting_table"),
        ("dirt", 0.75, 0.1875, "dirt"),
        ("gravel", 0.9, 0.225, "gravel"),
        ("veloren_snow", 0.75, 0.1875, "snow"),
        ("veloren_art_snow", 0.75, 0.1875, "snow"),
        ("snow", 0.3, 0.075, "snow"),
    ] {
        let kind = blocks.block_by_name(name).unwrap();
        // Check the drop table, effective tool and harvest permission for the same state.
        let state = blocks.default_state(kind);
        let item = items.block_drop(state).unwrap();
        let def = items.get(item).unwrap();
        assert_eq!(def.name.path(), drop, "{name}");
        assert_eq!((item.max_stack_size(), def.tool), (64, None), "{name}");
        let (tool_kind, tool) = tools
            .iter()
            .find(|(_, tool)| blocks.has_tag(state, tool.blocks))
            .expect("every timed block has a tool");
        let (hand_time, hand_drop) =
            voxel_assets::Tool::breaking(blocks, state, None);
        let (tool_time, tool_drop) =
            voxel_assets::Tool::breaking(blocks, state, Some(*tool));
        assert_eq!(hand_drop, !needed.contains(&name), "{name} by hand");
        assert!(tool_drop, "{name} with {tool_kind}");
        let seconds = [hand_time.as_secs_f64(), tool_time.as_secs_f64()];
        // Mining durations are rounded to nanoseconds before conversion to seconds.
        assert!(
            (seconds[0] - bare).abs() < 1e-6
                && (seconds[1] - tooled).abs() < 1e-6,
            "{name}: expected {bare}s by hand and {tooled}s with the {tool_kind}, got {seconds:?}"
        );
    }
}

/// The GPU paint palette mirrors the registry: default white first, the oak board tint present.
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
    assert!(entries.contains(&0x015E_9AC8), "oak board tint missing");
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
    let [fence, gate, planks] =
        ["oak_fence", "oak_fence_gate", "oak_planks"].map(mask);
    assert_ne!(fence, gate);
    assert_ne!(fence, planks);
    assert_ne!(gate, planks);
    assert_eq!(planks, mask("stone"), "full cubes share a silhouette");
    let colors: std::collections::HashSet<_> =
        named("oak_planks").iter().filter(|p| p[3] != 0).collect();
    assert!(
        colors.len() > 3,
        "each lit cube face must retain the wood grain"
    );
    assert_ne!(named("oak_planks"), named("stone"));
    assert_ne!(named("oak_fence"), named("birch_fence"));
    assert_ne!(named("cherry_fence_gate"), named("redwood_fence_gate"));
    // The transparent source preview has a readable waterline independent of full water optics.
    let alpha = |name| {
        named(name)
            .iter()
            .filter(|p| p[3] != 0)
            .map(|p| p[3])
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(alpha("water"), [107, 199].into());
    assert_ne!(mask("water"), mask("stone"));
    for material in ["glass", "veloren_ice"] {
        let values = alpha(material);
        assert!(
            values.len() > 1 && values.iter().all(|&a| a < 255),
            "{material} {values:?}"
        );
    }
    assert!(
        named("lamp")
            .iter()
            .any(|p| p[0] == 255 && p[1] > 205 && p[3] == 255)
    );
}

/// Stone tools share a hand pose and each has a
/// three-dimensional model, a hand pose and a visible inventory icon.
#[test]
fn stone_tools_load_as_unplaceable_single_items() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let icons = world.resource::<ItemIcons>();
    let images = world.resource::<Assets<Image>>();
    let mut stone_poses = Vec::new();
    for name in ["stone_pickaxe", "stone_axe", "stone_shovel"] {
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
        stone_poses.push(def.model.display);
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

/// No discarded surface find may remain as a block or item in the shipped registries.
#[test]
fn survival_materials_exclude_surface_finds() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let blocks = &app.world().resource::<Blocks>().0;
    let items = &app.world().resource::<Items>().0;
    for name in ["horizon:rock", "horizon:fallen_branch", "horizon:flint"] {
        assert!(blocks.block_by_name(name).is_none(), "{name}");
        assert!(items.by_name(&name.parse().unwrap()).is_none(), "{name}");
    }
    assert!(items.get(shipped(items, "stick")).unwrap().block.is_none());
    let stone = blocks.default_state(blocks.block_by_name("stone").unwrap());
    assert_eq!(items.block_drop(stone), Some(shipped(items, "cobblestone")));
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
    // One same-rock brick recipe per geology family augments the original 89 recipes.
    assert_eq!(recipes.len(), 98);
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
        Some(("birch_planks".into(), 4))
    );
    assert_eq!(
        craft(&[one("oak_planks"), None, one("oak_planks"), None], 2),
        Some(("stick".into(), 4))
    );
    // All three tool tiers use the same shape at the workbench.
    for (tool, pattern) in [
        ("pickaxe", ["XXX", " # ", " # "]),
        ("axe", ["XX ", "X# ", " # "]),
        ("shovel", [" X ", " # ", " # "]),
    ] {
        for (material, tier) in [
            ("oak_planks", "wooden"),
            ("iron_ingot", "iron"),
            ("cobblestone", "stone"),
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
                Some((format!("{tier}_{tool}"), 1)),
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
            "oak_log",
            "oak_planks",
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

/// A sturdy wall on either storey bends the current downward while preserving downstream drift.
#[test]
fn waterfall_push_uses_the_shipped_collision_shapes() {
    let rules = shipped_rules();
    let r = &rules.blocks.0;
    let block = |name| r.default_state(r.block_by_name(name).unwrap());
    let water = block("water");
    let falling = r.with_property(water, "level", "8").unwrap();
    let stream = r.with_property(water, "level", "1").unwrap();
    for wall in [IVec3::NEG_X, IVec3::NEG_X + IVec3::Y] {
        for (name, sturdy) in [
            ("stone", true),
            ("glass", true),
            ("stone_slab", false),
            ("veloren_ice", false),
        ] {
            // Resolve the wall once, independent of how many neighboring cells flow samples.
            let material = block(name);
            let flow = r.fluid_flow(|p| {
                if p == IVec3::ZERO {
                    falling
                } else if p == IVec3::X {
                    stream
                } else if p == wall {
                    material
                } else {
                    BlockId::AIR
                }
            });
            // The wall should dominate the direction without encoding the solver's coefficient.
            if sturdy {
                assert!(
                    flow.y < -0.9 && flow.x > 0.,
                    "{name} at {wall}: {flow}"
                );
                assert!(flow.is_normalized() && flow.z.abs() < 1e-6);
            } else {
                assert!(
                    flow.abs_diff_eq(Vec3::X, 1e-6),
                    "{name} at {wall}: {flow}"
                );
            }
        }
    }
    // A lower pool draws the current over open air, never through a solid ledge.
    for (lip, wanted) in [(BlockId::AIR, Vec3::X), (block("glass"), Vec3::ZERO)]
    {
        let flow = r.fluid_flow(|p| {
            if p == IVec3::ZERO || p == IVec3::X - IVec3::Y {
                water
            } else if p == IVec3::X {
                lip
            } else {
                BlockId::AIR
            }
        });
        assert_eq!(flow, wanted);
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
    let fence = default_id("oak_fence");
    let gate = default_id("oak_fence_gate");
    // A shared connection tag lets different woods meet without changing either identity.
    for adjacent in ["birch_fence", "cherry_fence_gate"] {
        let other = default_id(adjacent);
        let connected = registry.connected_state(fence, |side| {
            (side == Face::East).then_some(other)
        });
        assert_eq!(registry.property(connected, "east"), Some("true"));
        assert_eq!(
            registry.state(connected).block,
            registry.state(fence).block
        );
    }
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

/// Every sprite must survive mining, saving by name, wire IDs and state-specific placement.
#[test]
fn every_sprite_keeps_its_world_faces_and_placement() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let icons = world.resource::<ItemIcons>();
    let images = world.resource::<Assets<Image>>();
    let mut seen = std::collections::HashSet::new();
    for family in ["veloren_flora", "veloren_decor"] {
        let kind = blocks.block_by_name(family).unwrap();
        let def = blocks.block(kind);
        let base = items.block_item(kind).unwrap();
        for offset in 0..def.state_count {
            let id = BlockId(def.first_state.0 + offset);
            let species = blocks.property(id, "source_sprite").unwrap();
            let item = items.block_drop(id).unwrap();
            // Multiple orientations share a single item; snowy plants have one additional item.
            let source = blocks.item_source(id);
            if source == id {
                assert!(
                    seen.insert(item),
                    "{family}/{species} lost its identity"
                );
            } else {
                assert_eq!(items.block_drop(source), Some(item));
            }
            assert_eq!(blocks.state_by_name(&blocks.state_name(id)), Some(id));
            let entry = items.get(item).unwrap();
            let suffix = if blocks.property(id, "season") == Some("snow") {
                "/snow"
            } else {
                ""
            };
            // Even the first member must save with a permanent species name.
            assert_eq!(
                entry.name.path(),
                format!("{family}/{}{suffix}", species.to_ascii_lowercase())
            );
            assert_eq!(items.by_name(&entry.name), Some(item));
            assert_eq!(items.by_id(item.id()), Some(item));
            let stack = ItemStack::new(item, 1);
            assert!(
                stack.stacks_with(ItemStack::new(
                    items.block_drop(id).unwrap(),
                    2
                ))
            );
            assert_eq!(
                stack.stacks_with(ItemStack::new(base, 1)),
                source == def.first_state
            );
            let placement = entry.block.unwrap();
            assert_eq!(
                blocks.item_source(placement.placement_state(
                    blocks,
                    Face::West,
                    Vec3::Z
                )),
                source
            );
            assert!(placement.allows(blocks, id));
            assert_eq!(
                placement.allows(blocks, def.first_state),
                source == def.first_state
            );
            let state = blocks.item_model_at(source);
            let mut faces = Vec::new();
            state.for_each_face_group(IVec3::ZERO, |group| {
                faces.extend_from_slice(group)
            });
            if state.plant.is_some() {
                // The representative item is a solid volume, not the four crossed fallback faces.
                assert_eq!(entry.model.layer, Layer::Opaque);
                assert!(
                    entry.model.faces.len() >= 6
                        && entry.model.faces.iter().all(|f| f.voxel.is_some()),
                    "{species}"
                );
                for side in Face::ALL {
                    assert!(
                        entry
                            .model
                            .faces
                            .iter()
                            .any(|face| face.normal == side.normal().as_vec3()),
                        "{species} {side:?}"
                    );
                }
            } else {
                assert_eq!(entry.model.faces, faces, "{species}");
                assert_eq!(entry.model.layer, state.layer);
            }
            let icon = images.get(icons.get(item).unwrap()).unwrap();
            assert!(
                icon.data
                    .as_ref()
                    .unwrap()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] != 0),
                "{species}"
            );
        }
    }
}

/// Test all declared directions, including north-front external assets and south-front furnishings.
#[test]
fn placement_rotates_the_actual_faces_and_the_required_holder() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let table = &world.resource::<BlockTextures>().table.0;
    let front =
        |name: &str| table[&format!("horizon:block/{name}").parse().unwrap()];
    for (name, layer) in [
        ("chest", "chest_front"),
        ("carved_log", "trunk_top"),
        ("furnace", "furnace_front"),
        ("veloren_decor/chest", "chest_front"),
        ("veloren_decor/forge", "furnace_front"),
    ] {
        let def = items.get(shipped(items, name)).unwrap();
        let block = def.block.unwrap();
        assert!(
            def.model
                .faces
                .iter()
                .any(|f| f.texture == front(layer) && f.normal == Vec3::Z),
            "{name}"
        );
        for toward in Face::HORIZONTAL {
            for face in Face::ALL {
                let id = block.placement_state(
                    blocks,
                    face,
                    -toward.normal().as_vec3(),
                );
                assert_eq!(blocks.property(id, "facing"), Some(toward.name()));
                assert_eq!(items.block_drop(id), Some(def.item));
                let mut found = false;
                blocks.state(id).for_each_face_group(IVec3::ZERO, |group| {
                    found |= group.iter().any(|f| {
                        f.texture == front(layer)
                            && f.normal == toward.normal().as_vec3()
                    });
                });
                assert!(found, "{name} {toward:?}");
                if name == "furnace" {
                    let lit = blocks.furnace_lit(id, true).unwrap();
                    assert_eq!(blocks.property(id, "lit"), Some("false"));
                    assert_eq!(
                        blocks.property(lit, "facing"),
                        Some(toward.name())
                    );
                    assert!(!block.allows(blocks, lit));
                }
            }
        }
    }
    let family = blocks.block(blocks.block_by_name("veloren_decor").unwrap());
    let mut directional = 0;
    let mut on_wall = 0;
    for species in family.sprite_variants().unwrap() {
        let base = blocks
            .with_property(family.first_state, "source_sprite", species)
            .unwrap();
        let item = items.block_drop(base).unwrap();
        let block = items.get(item).unwrap().block.unwrap();
        let Some(north) = blocks.with_property(base, "facing", "north") else {
            assert_eq!(
                block.placement_state(blocks, Face::East, Vec3::Z),
                base
            );
            continue;
        };
        directional += 1;
        let wall = blocks.support(north).unwrap().0 == Face::South;
        on_wall += usize::from(wall);
        for face in Face::HORIZONTAL {
            // A different view direction disambiguates a wall click from a free-standing prop.
            let id =
                block.placement_state(blocks, face, face.normal().as_vec3());
            let front = if wall { face } else { face.opposite() };
            assert_eq!(blocks.property(id, "facing"), Some(front.name()));
            assert_eq!(items.block_drop(id), Some(item));
            let holder = if wall {
                face.opposite()
            } else {
                blocks.support(base).unwrap().0
            };
            assert_eq!(blocks.support(id), Some((holder, SupportType::Full)));
            assert_eq!(blocks.state_by_name(&blocks.state_name(id)), Some(id));
        }
    }
    assert_eq!((directional, on_wall), (167, 21));
}

/// Seasonal items pin exactly one row set. Absolute roots still choose the specimen and turn.
#[test]
fn harvested_plants_keep_only_species_and_season() {
    let rules = shipped_rules();
    let blocks = &rules.blocks.0;
    let items = &rules.items.0;
    let mut seasons = 0;
    for i in 0..blocks.state_count() {
        let source = BlockId(i as u16);
        let Some(plant) = blocks.state(source).plant else {
            continue;
        };
        let Some(snow) = plant.snow else { continue };
        seasons += 1;
        let mut forms = Vec::new();
        for (winter, range) in [(false, plant.normal), (true, snow)] {
            let state = blocks.harvest_state(source, || winter);
            let drop = items.block_drop(state).unwrap();
            let placement = items.get(drop).unwrap().block.unwrap();
            let placed = placement.placement_state(blocks, Face::Up, Vec3::Z);
            let model = blocks.state(placed).plant.unwrap();
            assert_eq!(model.variants(|| !winter), range);
            assert_eq!(items.block_drop(placed), Some(drop));
            let mut rows = std::collections::BTreeSet::new();
            for x in -65..=65 {
                let at = IVec3::new(x, 64, -31);
                let expected = range.pose(at);
                let edge = IVec3::splat(32);
                let (chunk, local) = (at.div_euclid(edge), at.rem_euclid(edge));
                let actual = model.normal.pose(chunk * 32 + local);
                assert_eq!(
                    (actual.row, actual.turn),
                    (expected.row, expected.turn)
                );
                rows.insert(actual.row);
            }
            assert_eq!(rows.len(), usize::from(range.count.get()));
            forms.push(drop);
        }
        assert_ne!(forms[0], forms[1]);
    }
    assert_eq!(seasons, 8);
}

/// Decor entries sharing a model share its icon; entries with different models never
/// collide in the icon cache, even when their first material is the same.
#[test]
fn door_icons_follow_models() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let items = &world.resource::<Items>().0;
    let icons = world.resource::<ItemIcons>();
    let [haniwa, terracotta, door, bone] = [
        "veloren_decor/haniwakeydoor",
        "veloren_decor/terracottakeydoor",
        "veloren_decor/door",
        "veloren_decor/bonekeydoor",
    ]
    .map(|s| shipped(items, s));
    assert_ne!(haniwa, terracotta);
    assert!(std::sync::Arc::ptr_eq(
        &items.get(haniwa).unwrap().model,
        &items.get(terracotta).unwrap().model
    ));
    assert_eq!(icons.get(haniwa), icons.get(terracotta));
    assert!(!std::sync::Arc::ptr_eq(
        &items.get(door).unwrap().model,
        &items.get(bone).unwrap().model
    ));
    assert_ne!(icons.get(door), icons.get(bone));
}

/// Reconstruct the occupied grid independently. Every exposed micro-face and
/// only those faces must survive the item mesh's run merging with its exact pigment.
#[test]
fn plant_items_cover_the_representative_volume_without_internal_faces() {
    use std::collections::HashMap;
    use voxel_block::plant::layout;
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let atlas = world.resource::<BlockTextures>().plants.as_ref().unwrap();
    let bytes = world
        .resource::<Assets<Image>>()
        .get(atlas)
        .unwrap()
        .data
        .as_deref()
        .unwrap();
    let rows = bytes.as_chunks::<{ layout::WIDTH * 4 }>().0;
    let mut checked = 0;
    for entry in world.resource::<Items>().0.iter() {
        let Some(block) = entry.block else { continue };
        let Some(plant) = blocks.state(block.default_state(blocks)).plant
        else {
            continue;
        };
        let row = rows[usize::from(plant.normal.first)].as_chunks::<4>().0;
        let [side, height, start, _] = row[0].map(usize::from);
        let mut occupied = HashMap::new();
        for y in 0..height {
            for z in 0..side {
                for x in 0..side {
                    let pixel =
                        row[start * layout::ALIGN + x + side * (z + side * y)];
                    if pixel[3] != 0 {
                        occupied.insert(
                            IVec3::new(x as i32, y as i32, z as i32),
                            pixel,
                        );
                    }
                }
            }
        }
        let mut expected = HashMap::<_, i32>::new();
        for (cell, pixel) in occupied.iter() {
            for side in Face::ALL {
                if !occupied.contains_key(&(*cell + side.normal())) {
                    *expected.entry((side, *pixel)).or_default() += 1;
                }
            }
        }
        let mut seen = HashMap::<_, i32>::new();
        for face in &entry.model.faces {
            let voxel = face.voxel.expect("actual atlas pigment");
            let normal = Face::from_normal(face.normal.as_ivec3()).unwrap();
            let [a, b, _, d] = face.corners;
            let area =
                (b - a).cross(d - a).dot(face.normal) * layout::UNITS.powi(2);
            assert!(area > 0.99 && (area - area.round()).abs() < 0.0001);
            *seen.entry((normal, voxel.rgba)).or_default() +=
                area.round() as i32;
            assert_eq!(voxel.tint, plant.tint.filter(|_| voxel.rgba[3] < 255));
        }
        assert_eq!(seen, expected, "{}", entry.name);
        // Ground poses and hand grips both use the model's lower edge. A
        // short specimen cannot float above an invisible unit-height box.
        let bottom = entry
            .model
            .faces
            .iter()
            .flat_map(|face| face.corners)
            .map(|p| p.y)
            .fold(f32::INFINITY, f32::min);
        assert!(
            bottom.abs() < 1e-5,
            "{} floats {bottom} above the grip",
            entry.name
        );
        checked += 1;
    }
    // The 116 ordinary species plus eight explicit snow forms share atlas rows.
    assert_eq!(checked, 124);
}

/// Inventory projections must retain the same botanical differences as the world models.
#[test]
fn plant_icons_separate_leaf_stem_and_petals() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let items = &world.resource::<Items>().0;
    let icons = world.resource::<ItemIcons>();
    let images = world.resource::<Assets<Image>>();
    let [grass, medium, red, blue] = [
        "veloren_flora/shortgrass",
        "veloren_flora/mediumgrass",
        "veloren_flora/redflower",
        "veloren_flora/blueflower",
    ]
    .map(|name| shipped(items, name));
    assert_ne!(grass, medium);
    assert_ne!(icons.get(grass), icons.get(medium));
    assert_ne!(icons.get(red), icons.get(blue));
    assert_ne!(icons.get(red), icons.get(grass));
    let icon = images.get(icons.get(red).unwrap()).unwrap();
    let edge = icon.width() as usize;
    let pixels = icon.data.as_ref().unwrap().as_chunks::<4>().0;
    // The longest visible axis should leave only the one-pixel gutter on each end.
    let covered: Vec<_> = pixels
        .iter()
        .enumerate()
        .filter(|(_, p)| p[3] > 0)
        .map(|(i, _)| i)
        .collect();
    assert!([true, false].into_iter().any(|horizontal| {
        let axis = covered
            .iter()
            .map(|i| if horizontal { i % edge } else { i / edge });
        axis.clone().min() == Some(1) && axis.max() == Some(edge - 2)
    }));
    for (name, petals) in [
        ("redflower", [true, false, false]),
        ("blueflower", [false, false, true]),
        ("pinkflower", [true, false, true]),
        ("whiteflower", [true, true, true]),
    ] {
        let item = shipped(items, &format!("veloren_flora/{name}"));
        let icon = images.get(icons.get(item).unwrap()).unwrap();
        let pixels = icon.data.as_ref().unwrap().as_chunks::<4>().0;
        let mut leaves = 0;
        let mut bloom = 0;
        for &[r, g, b, a] in pixels {
            if a == 0 {
                continue;
            }
            if g > r && g > b {
                leaves += 1;
            }
            if [r > 155, g > 155, b > 155] == petals {
                bloom += 1;
            }
        }
        assert!(
            leaves > 8 && bloom > 8,
            "{name}: leaves={leaves} petals={bloom}"
        );
    }
}

/// Natural materials share the ordinary block's texture and stack. Orientation,
/// illumination and connection properties never create extra item variants.
#[test]
fn ordinary_drops_share_materials_and_preserve_survival_conversions() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    // Geology maps raw rock, ore and ground finds to distinct survival drops.
    let geology = Geology::manifest().drops();
    for kind in (1..=u16::MAX).take(blocks.block_count() - 1) {
        let def = blocks.block(kind);
        if def.sprite_variants().is_some() {
            continue;
        }
        let name = def.name.path();
        let expected = match name {
            "coal_ore" | "veloren_coal" => "coal",
            "iron_ore" | "veloren_iron" => "raw_iron",
            "stone"
            | "veloren_rock"
            | "veloren_glowing_rock"
            | "veloren_weak_rock"
            | "veloren_glowing_weak_rock" => "cobblestone",
            "veloren_art_snow" | "veloren_snow" => "snow",
            "veloren_grass" => "grass",
            "veloren_earth" => "dirt",
            "veloren_sand" => "sand",
            _ => geology.get(name).map_or(name, String::as_str),
        };
        let item = shipped(items, expected);
        for offset in 0..def.state_count {
            let state = BlockId(def.first_state.0 + offset);
            // Only natural trunks and explicitly frosted leaves change the base wood identity.
            let drop = if blocks.property(state, "axis") == Some("natural") {
                shipped(items, &name.replace("_log", "_wood"))
            } else if blocks.property(state, "frosted") == Some("true") {
                shipped(items, &format!("{name}/frosted"))
            } else if blocks.property(state, "season") == Some("snow") {
                shipped(items, &format!("{name}/snow"))
            } else {
                item
            };
            assert_eq!(
                items.block_drop(state),
                Some(drop),
                "{name} + {offset}"
            );
        }
        // Intentional conversions have a distinct block icon. Ordinary aliases such as
        // the two snow blocks must still share the appearance of their survival drop.
        let icon = if geology.contains_key(name)
            || matches!(expected, "coal" | "raw_iron" | "stick" | "cobblestone")
        {
            items.block_item(kind).unwrap()
        } else {
            item
        };
        let entry = items.get(icon).unwrap();
        if blocks.item_model(kind).plant.is_some() {
            // The persistent block layer describes the old fallback mesh, not the volume.
            assert!(entry.model.faces.iter().all(|f| f.voxel.is_some()));
            continue;
        }
        let mut textures = Vec::new();
        blocks
            .item_model(kind)
            .for_each_face_group(IVec3::ZERO, |group| {
                textures.extend(group.iter().map(|f| f.texture));
            });
        assert!(
            entry.model.faces.iter().map(|f| f.texture).eq(textures),
            "{name}"
        );
    }
}

/// No item-only brown band may replace the exposed grass on either side.
#[test]
fn grass_icon_keeps_the_world_sides_to_the_base() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let item = shipped(&world.resource::<Items>().0, "grass");
    let handle = world.resource::<ItemIcons>().get(item).unwrap();
    let image = world.resource::<Assets<Image>>().get(handle).unwrap();
    let pixels = image.data.as_ref().unwrap();
    for (x, y) in [(32, 16), (16, 30), (48, 30), (16, 47), (48, 47)] {
        let i = (y * image.width() as usize + x) * 4;
        let [r, g, b, a] = pixels[i..i + 4] else {
            unreachable!()
        };
        assert_ne!(a, 0);
        assert!(g > r && g > b, "{x},{y} = {r},{g},{b}");
    }
}

/// Match the unlit world texture and palette across the centre of the top face.
/// Adjacent biome changes are lazy, reversible and independent of stack identity.
#[test]
fn local_inventory_pixels_match_linear_world_materials() {
    use voxel_assets::IconTint;
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world_mut();
    let mut icons = world.remove_resource::<ItemIcons>().unwrap();
    let items = world.resource::<Items>().clone();
    let blocks = world.resource::<Blocks>().clone();
    let textures = world.resource::<BlockTextures>().clone();
    let mut images = world.resource_mut::<Assets<Image>>();
    let settings: serde_json::Value =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    let palettes = [(10, "savanna"), (15, "river_valley"), (8, "meadow")].map(
        |(biome, name)| IconTint {
            biome,
            colors: ["grass", "foliage", "water"].map(|kind| {
                serde_json::from_value(
                    settings["biome_colors"][name][kind].clone(),
                )
                .unwrap()
            }),
        },
    );
    let linear = |rgb: [u8; 3]| {
        Vec3::from_array(
            rgb.map(|v| Srgba::gamma_function(f32::from(v) / 255.)),
        )
    };
    let count = images.len();
    let stone = shipped(&items.0, "stone");
    for palette in palettes {
        assert_eq!(
            icons.for_biome(stone, Some(palette), &mut images).as_ref(),
            icons.get(stone)
        );
    }
    assert_eq!(images.len(), count);
    for name in ["grass", "oak_leaves", "maple_leaves", "birch_leaves"] {
        let item = shipped(&items.0, name);
        let def = items.0.get(item).unwrap();
        let top = def
            .model
            .faces
            .iter()
            .find(|face| face.normal == Vec3::Y)
            .unwrap();
        let paint = blocks.0.paint(top.paint);
        let texture = images.get(&textures.array).unwrap();
        let bytes = texture.data.as_deref().unwrap();
        let stride = bytes.len()
            / texture.texture_descriptor.size.depth_or_array_layers as usize;
        // Invert the 2:1 camera on an interior scanline. New species textures
        // may have a hole in the centre, so compare every covered texel here.
        let [a, b, _, d] = top.corners;
        let samples: Vec<_> = (20..=44)
            .filter_map(|x| {
                let offset = (x as f32 + 0.5 - 32.) / 62.;
                let p = Vec3::new(0.5 + offset, 1., 0.5 - offset) - a;
                let uv = top.uv_at(Vec2::new(p.dot(b - a), p.dot(d - a)));
                let xy = (uv * texture.width() as f32).as_usizevec2();
                let i = usize::from(top.texture.base_layer) * stride
                    + 4 * (xy.y * texture.width() as usize + xy.x);
                let &[r, g, b, alpha] = bytes[i..].first_chunk().unwrap();
                (alpha != 0).then(|| (x, linear([r, g, b]), alpha))
            })
            .collect();
        assert!(!samples.is_empty(), "{name}");
        let mut seen = std::collections::HashSet::new();
        for palette in palettes {
            let handle =
                icons.for_biome(item, Some(palette), &mut images).unwrap();
            assert_eq!(
                icons.for_biome(item, Some(palette), &mut images),
                Some(handle.clone())
            );
            assert!(seen.insert(handle.id()));
            let tint = if name == "grass" {
                linear(palette.colors[0])
            } else {
                linear(paint.tint).lerp(linear(palette.colors[1]), 0.11)
            };
            let icon = images.get(&handle).unwrap();
            assert_eq!(icon.width(), 64, "{name}");
            for &(x, pigment, alpha) in &samples {
                let expected = ((pigment * tint)
                    .map(Srgba::gamma_function_inverse)
                    * 255.)
                    .round()
                    .as_u8vec3()
                    .to_array();
                let pixel =
                    icon.get_color_at(x, 16).unwrap().to_srgba().to_u8_array();
                for (actual, reference) in pixel.into_iter().zip(expected) {
                    assert!(
                        actual.abs_diff(reference) <= 1,
                        "{name} {palette:?} x={x} {pixel:?} {expected:?}"
                    );
                }
                assert_eq!(pixel[3], alpha);
            }
        }
        assert_eq!(
            icons.for_biome(item, None, &mut images).as_ref(),
            icons.get(item)
        );
    }
    assert_eq!(images.len(), count + 12);
    // Only the leaf tissue of a mixed plant changes; the authored pink petals are identical.
    let pink = shipped(&items.0, "veloren_flora/pinkflower");
    let [dry, wet] = [palettes[0], palettes[1]].map(|tint| {
        let handle = icons.for_biome(pink, Some(tint), &mut images).unwrap();
        images.get(&handle).unwrap().data.clone().unwrap()
    });
    let mut fixed = 0;
    let mut tinted = 0;
    for (a, b) in dry.as_chunks::<4>().0.iter().zip(wet.as_chunks::<4>().0) {
        if a[0] > a[1] && a[2] > a[1] {
            assert_eq!(a, b);
            fixed += 1;
        }
        if a != b {
            tinted += 1;
        }
    }
    assert!(fixed > 8 && tinted > 8);
}

/// Optional turf art resolves by name even if a pack omits a layer or reorders both.
#[test]
fn turf_variant_layers_are_optional_and_independent() {
    use voxel_block::TextureRef;
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let mut textures = app.world().resource::<BlockTextures>().clone();
    textures.table.0.clear();
    assert_eq!(textures.turf_layers(), UVec4::ZERO);
    for (name, base_layer, expected) in [
        ("turf", 16, [16, 16, 16, 0]),
        ("turf_top_tufts", 4, [16, 16, 4, 1]),
        ("turf_top_blades", 42, [16, 42, 4, 1]),
    ] {
        textures.table.0.insert(
            format!("block/{name}").parse().unwrap(),
            TextureRef { base_layer },
        );
        assert_eq!(textures.turf_layers().to_array(), expected);
    }
}

/// Terracotta color identifies the item itself. Crafting, pickup, and placement must
/// not collapse two bands into the same stack or change a band's fixed material.
#[test]
fn terracotta_bands_keep_distinct_pickaxe_drops_and_fixed_colors() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let registry = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let pick = items.get(shipped(items, "stone_pickaxe")).unwrap().tool;
    let mut swatches = std::collections::HashSet::new();
    let mut icons = std::collections::HashSet::new();
    for hue in ["brown", "orange", "red", "white", "yellow"] {
        let name = format!("{hue}_terracotta");
        let state =
            registry.default_state(registry.block_by_name(&name).unwrap());
        assert!(voxel_assets::Tool::breaking(registry, state, pick).1);
        assert!(!voxel_assets::Tool::breaking(registry, state, None).1);
        let item = items.block_drop(state).unwrap();
        assert_eq!(item, shipped(items, &name));
        let def = items.get(item).unwrap();
        let placed =
            def.block
                .unwrap()
                .placement_state(registry, Face::Up, Vec3::NEG_Z);
        assert_eq!(placed, state);
        let paint = registry.paint(def.model.faces[0].paint);
        assert!(paint.biome.is_none());
        assert!(swatches.insert(paint.tint));
        assert!(
            icons.insert(world.resource::<ItemIcons>().get(item).unwrap().id())
        );
    }
}

/// Natural logs and raw rock reach stone tools. New iron minerals and coal have no old uses.
#[test]
fn woodland_to_stone_uses_real_drops_and_recipe_results() {
    let rules = shipped_rules();
    let blocks = &rules.blocks.0;
    let items = &rules.items.0;
    let recipes = &rules.recipes.0;
    let harvest = |name: &str, held: Option<ItemStack>| {
        // Exercise the actual natural state rather than the placed log's default axis.
        let block = blocks.state_by_name(name).expect("terrain material");
        let tool = held.and_then(|s| items.get(s.item).unwrap().tool);
        let (_, drops) = voxel_assets::Tool::breaking(blocks, block, tool);
        if drops {
            items.block_drop(block).map(|item| ItemStack::new(item, 1))
        } else {
            None
        }
    };
    let log = harvest("redwood_log[axis=natural]", None).expect("hand harvest");
    assert_eq!(log.item, shipped(items, "redwood_wood"));
    let planks = recipes
        .craft(&[Some(log), None, None, None], 2)
        .expect("redwood planks");
    let stick = recipes
        .craft(&[Some(planks), None, Some(planks), None], 2)
        .expect("sticks");
    let make_pick = |head| {
        recipes
            .craft(
                &[
                    Some(head),
                    Some(head),
                    Some(head),
                    None,
                    Some(stick),
                    None,
                    None,
                    Some(stick),
                    None,
                ],
                3,
            )
            .expect("workbench pickaxe")
    };
    let wood = make_pick(planks);
    assert_eq!(wood.item, shipped(items, "wooden_pickaxe"));
    // Use a regional outcrop and actual vein states, since old clusters leave natural terrain.
    let cobble = harvest("basalt_raw", Some(wood)).expect("local cobblestone");
    assert_eq!(cobble.item, shipped(items, "basalt_cobble"));
    let stone = make_pick(cobble);
    assert_eq!(stone.item, shipped(items, "stone_pickaxe"));
    let mut ring = [Some(cobble); 9];
    ring[4] = None;
    assert_eq!(
        recipes.craft(&ring, 3).unwrap().item,
        shipped(items, "furnace")
    );
    for (mineral, host) in [
        ("hematite", "basalt"),
        ("magnetite", "limestone"),
        ("limonite", "shale"),
        ("lignite", "sandstone"),
        ("bituminous_coal", "shale"),
    ] {
        let state = format!("ore_{mineral}[host={host}]");
        assert!(harvest(&state, Some(wood)).is_none());
        let raw = harvest(&state, Some(stone)).expect("stone-tier harvest");
        assert_eq!(raw.item, shipped(items, &format!("raw_{mineral}")));
        assert_eq!(recipes.smelting(raw), None, "{state}");
        assert_eq!(recipes.burn_time(raw.item), None, "{state}");
    }
    for gem in ["diamond", "emerald"] {
        assert!(
            harvest(&format!("ore_{gem}[host=granite]"), Some(stone)).is_none()
        );
    }
}

/// A harvested trunk supplies both the first furnace fuel and the input for charcoal.
#[test]
fn harvested_wood_fuels_the_first_charcoal() {
    let rules = shipped_rules();
    let items = &rules.items.0;
    let recipes = &rules.recipes.0;
    let trunk = rules
        .blocks
        .0
        .state_by_name("oak_log[axis=natural]")
        .unwrap();
    let wood = items.block_drop(trunk).unwrap();
    assert_eq!(wood, shipped(items, "oak_wood"));
    let charcoal = recipes.smelting(ItemStack::new(wood, 1)).unwrap();
    assert_eq!(
        charcoal.result(),
        ItemStack::new(shipped(items, "charcoal"), 1)
    );
    assert_eq!(charcoal.cooking_time(), 200);
    for fuel in [
        wood,
        shipped(items, "oak_log"),
        shipped(items, "oak_planks"),
    ] {
        assert_eq!(recipes.burn_time(fuel), Some(300));
        assert!(recipes.burn_time(fuel).unwrap() >= charcoal.cooking_time());
    }
    assert_eq!(recipes.burn_time(charcoal.result().item), Some(1600));
}

/// Explicitly supplied legacy materials still unlock iron without assuming natural deposits.
#[test]
fn supplied_legacy_coal_and_iron_still_make_an_iron_pickaxe() {
    let rules = shipped_rules();
    let blocks = &rules.blocks.0;
    let items = &rules.items.0;
    let recipes = &rules.recipes.0;
    let coal = shipped(items, "coal");
    let raw = shipped(items, "raw_iron");
    let wood = items.get(shipped(items, "wooden_pickaxe")).unwrap().tool;
    let stone = items.get(shipped(items, "stone_pickaxe")).unwrap().tool;
    for (source, drop) in [
        ("iron_ore", raw),
        ("veloren_iron", raw),
        ("coal_ore", coal),
        ("veloren_coal", coal),
    ] {
        let id = blocks.state_by_name(source).unwrap();
        assert_eq!(items.block_drop(id), Some(drop), "{source}");
        assert_eq!(
            Tool::breaking(blocks, id, wood).1,
            drop == coal,
            "{source}"
        );
        assert!(Tool::breaking(blocks, id, stone).1, "{source}");
    }
    let iron = recipes
        .smelting(ItemStack::new(raw, 1))
        .expect("legacy iron");
    assert!(recipes.burn_time(coal).unwrap() >= iron.cooking_time() * 3);
    let ingot = Some(iron.result());
    let stick = Some(ItemStack::new(shipped(items, "stick"), 1));
    let grid = [ingot, ingot, ingot, None, stick, None, None, stick, None];
    assert_eq!(
        recipes.craft(&grid, 3),
        Some(ItemStack::new(shipped(items, "iron_pickaxe"), 1))
    );
}

/// All building materials of every family round-trip independently. Planks may
/// share an ingredient tag without merging their actual inventory stacks.
#[test]
fn species_survive_mining_stacking_crafting_and_placement() {
    let rules = shipped_rules();
    let blocks = &rules.blocks.0;
    let items = &rules.items.0;
    let recipes = &rules.recipes.0;
    let settings: serde_json::Value =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    let families = settings["blocks"]["woodland"].as_object().unwrap();
    assert_eq!(families.len(), 17);
    // A full survey samples plain logs and leaves separately from building products.
    let mut bag = voxel_inventory::Container::<36>::default();
    let mut stock = voxel_inventory::Container::<51>::default();
    let stick = Some(ItemStack::new(shipped(items, "stick"), 1));
    let mut boards = Vec::new();
    for (species, pair) in families {
        let [log, _, planks, fence, gate] =
            ["log", "leaves", "planks", "fence", "fence_gate"].map(|kind| {
                let name = format!("{species}_{kind}");
                let item = shipped(items, &name);
                if matches!(kind, "log" | "leaves") {
                    assert_eq!(pair[kind], format!("horizon:{name}"));
                }
                let block =
                    blocks.block_by_name(&name).expect("distinct block");
                let def = blocks.block(block);
                for offset in 0..def.state_count {
                    let state = BlockId(def.first_state.0 + offset);
                    let expected = match kind {
                        "log"
                            if blocks.property(state, "axis")
                                == Some("natural") =>
                        {
                            shipped(items, &format!("{species}_wood"))
                        },
                        "leaves"
                            if blocks.property(state, "frosted")
                                == Some("true") =>
                        {
                            shipped(items, &format!("{name}/frosted"))
                        },
                        _ => item,
                    };
                    assert_eq!(items.block_drop(state), Some(expected));
                }
                let placement =
                    items.get(item).unwrap().block.expect("placeable");
                let placed =
                    placement.placement_state(blocks, Face::East, Vec3::Z);
                assert_eq!(blocks.state(placed).block, block);
                if kind == "log" {
                    assert_eq!(blocks.property(placed, "axis"), Some("x"));
                }
                if matches!(kind, "planks" | "fence" | "fence_gate") {
                    assert_eq!(stock.insert(ItemStack::new(item, 1)), 0);
                } else {
                    assert_eq!(bag.insert(ItemStack::new(item, 1)), 0);
                }
                ItemStack::new(item, 1)
            });
        let result = recipes.craft(&[Some(log), None, None, None], 2).unwrap();
        assert_eq!(result, ItemStack::new(planks.item, 4));
        assert_eq!(recipes.burn_time(log.item), Some(300));
        assert_eq!(recipes.burn_time(planks.item), Some(300));
        let wood = Some(planks);
        let posts = [wood, stick, wood, wood, stick, wood, None, None, None];
        let hinges = [stick, wood, stick, stick, wood, stick, None, None, None];
        assert_eq!(
            recipes.craft(&posts, 3),
            Some(ItemStack::new(fence.item, 3))
        );
        assert_eq!(recipes.craft(&hinges, 3), Some(gate));
        assert_eq!(recipes.burn_time(fence.item), Some(300));
        assert_eq!(recipes.burn_time(gate.item), Some(300));
        if let Some(previous) = boards.last() {
            let mut mixed = posts;
            mixed[0] = *previous;
            assert_eq!(recipes.craft(&mixed, 3), None, "ambiguous mixed rails");
        }
        boards.push(wood);
    }
    let mut harvested = bag.as_ref().iter().flatten();
    assert_eq!(harvested.clone().count(), 34);
    assert!(harvested.all(|s| s.count == 1));
    assert!(
        stock
            .as_ref()
            .iter()
            .all(|slot| slot.is_some_and(|s| s.count == 1))
    );
    let table = recipes.craft(&boards[..4], 2).expect("mixed timber");
    assert_eq!(table.item, shipped(items, "crafting_table"));
}

/// Each species has its own bark, two legal timber forms and a snow cap independent of location.
#[test]
fn tree_materials_match_natural_bark_and_preserve_leaf_snow() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let world = app.world();
    let blocks = &world.resource::<Blocks>().0;
    let items = &world.resource::<Items>().0;
    let textures = &world.resource::<BlockTextures>().table.0;
    let settings: serde_json::Value =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    let logs = blocks.tag(&"horizon:logs".parse().unwrap()).unwrap();
    for species in settings["blocks"]["woodland"].as_object().unwrap().keys() {
        let lookup = |suffix: &str| {
            blocks
                .state_by_name(&format!("{species}_{suffix}"))
                .unwrap()
        };
        let item =
            |suffix: &str| shipped(items, &format!("{species}_{suffix}"));
        let natural = lookup("log[axis=natural]");
        let bark = if species == "birch" {
            "birch_log"
        } else {
            "bark"
        };
        let texture =
            textures[&format!("horizon:block/{bark}").parse().unwrap()];
        assert_eq!(items.block_drop(natural), Some(item("wood")));
        assert!(
            blocks
                .with_property(lookup("wood"), "axis", "natural")
                .is_none()
        );
        let model = &items.get(item("wood")).unwrap().model;
        blocks
            .state(natural)
            .for_each_face_group(IVec3::ZERO, |faces| {
                assert_eq!(model.faces, faces, "{species}");
                assert_eq!(faces.len(), 6);
                assert!(faces.iter().all(|f| f.texture == texture));
            });
        for kind in ["log", "wood"] {
            let placement = items.get(item(kind)).unwrap().block.unwrap();
            for face in Face::ALL {
                let axis = match face {
                    Face::East | Face::West => "x",
                    Face::Up | Face::Down => "y",
                    Face::North | Face::South => "z",
                };
                let state = placement.placement_state(blocks, face, Vec3::Z);
                assert_eq!(state, lookup(&format!("{kind}[axis={axis}]")));
                assert_eq!(items.block_drop(state), Some(item(kind)));
                assert!(blocks.has_tag(state, logs));
                assert_eq!(
                    blocks.block_of(state).hardness,
                    blocks.block_of(natural).hardness
                );
                blocks
                    .state(state)
                    .for_each_face_group(IVec3::ZERO, |group| {
                        let ends = group
                            .iter()
                            .filter(|f| f.texture != texture)
                            .count();
                        assert_eq!(
                            ends,
                            if kind == "wood" { 0 } else { 2 },
                            "{species} {axis}"
                        );
                    });
            }
        }
        for (snow, suffix) in [(false, "leaves"), (true, "leaves/frosted")] {
            let state = lookup(&format!("leaves[frosted={snow}]"));
            let def = items.get(item(suffix)).unwrap();
            assert_eq!(items.block_drop(state), Some(def.item));
            assert_eq!(
                def.block
                    .unwrap()
                    .placement_state(blocks, Face::Up, Vec3::X),
                state
            );
            let fixed = def
                .model
                .faces
                .iter()
                .filter(|f| blocks.paint(f.paint).biome.is_none())
                .count();
            assert_eq!(fixed, if snow { 5 } else { 0 });
            assert!(def.model.faces.iter().any(
                |f| blocks.paint(f.paint).biome == Some(BiomeTint::Foliage)
            ));
        }
    }
}

/// Both crafting grids accept a solid square of one kind of log and no wood-to-log shortcut.
#[test]
fn wood_recipes_accept_only_four_matching_logs_and_either_single_material() {
    let rules = shipped_rules();
    let items = &rules.items.0;
    let book = &rules.recipes.0;
    let settings: serde_json::Value =
        serde_json::from_str(PACK_SETTINGS).unwrap();
    let mut previous = None;
    for species in settings["blocks"]["woodland"].as_object().unwrap().keys() {
        let [log, wood, boards] = ["log", "wood", "planks"].map(|suffix| {
            ItemStack::new(shipped(items, &format!("{species}_{suffix}")), 1)
        });
        let result = Some(ItemStack::new(wood.item, 3));
        assert_eq!(book.craft(&[Some(log); 4], 2), result);
        let mut large = [None; 9];
        for slot in [4, 5, 7, 8] {
            large[slot] = Some(log);
        }
        assert_eq!(book.craft(&large, 3), result);
        for input in [log, wood] {
            assert_eq!(
                book.craft(&[None, Some(input), None, None], 2),
                Some(ItemStack::new(boards.item, 4))
            );
            assert_eq!(book.burn_time(input.item), Some(300));
            assert_eq!(
                book.smelting(input).unwrap().result().item,
                shipped(items, "charcoal")
            );
            assert_eq!(
                book.craft(&[Some(input), Some(input), None, None], 2),
                None
            );
        }
        for invalid in [None, Some(wood), previous] {
            assert_eq!(
                book.craft(&[Some(log), Some(log), Some(log), invalid], 2),
                None
            );
        }
        assert_eq!(book.craft(&[Some(wood); 4], 2), None);
        previous = Some(log);
    }
}

/// Both forms of reed and every harvested plant resolve to exact, selectable item IDs.
#[test]
fn wildlife_diets_match_harvested_items_and_keep_the_first_tip() {
    use voxel_core::AnimalKind;
    let rules = shipped_rules();
    for (kind, names) in [
        (
            AnimalKind::Sailbuck,
            [
                "veloren_flora/shortgrass",
                "veloren_flora/savannagrass",
                "veloren_flora/tallsavannagrass",
            ],
        ),
        (
            AnimalKind::Hazelcurl,
            [
                "veloren_flora/wildflax",
                "veloren_flora/lingonberry",
                "veloren_flora/blueberry",
            ],
        ),
        (
            AnimalKind::Reedheron,
            ["veloren_flora/reed", "veloren_flora/longgrass", "reed"],
        ),
    ] {
        let ids = names.map(|name| shipped(&rules.items.0, name).id());
        assert_eq!(rules.animal_foods.diet(kind).first(), ids.first());
        assert_eq!(rules.animal_foods.diet(kind).len(), 3);
        for id in ids {
            assert!(rules.animal_foods.accepts(kind, id));
            assert!(
                AnimalKind::ALL
                    .into_iter()
                    .filter(|other| *other != kind)
                    .all(|other| !rules.animal_foods.accepts(other, id))
            );
            assert!(
                (0..rules.blocks.0.state_count()).any(|state| {
                    rules
                        .items
                        .0
                        .block_drop(BlockId(state as u16))
                        .is_some_and(|item| item.id() == id)
                }),
                "missing harvest path for {kind:?} item {id}"
            );
        }
    }
}
