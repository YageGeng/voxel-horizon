//! Real-world distribution and independent whole-site consistency checks.
use glam::{IVec2, IVec3, Vec3Swizzles};
use std::collections::{BTreeMap, BTreeSet};
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Biome, Chunk, ChunkPos};
use voxel_worldgen::{
    RuinKind, RuinLayouts, RuinRejection, RuinSite, TerrainGenerator,
    TerrainSurface, WaterBody, WorldgenConfig,
};

use super::pack;

const GRID: i32 = 64;
const MAX_WRITES: usize = 128;

/// Reference material lookup and terrain samples for one seed's placement checks.
struct Survey<'a> {
    generator: TerrainGenerator,
    blocks: &'a BlockRegistry,
}

impl<'a> Survey<'a> {
    /// Compile one pack for the whole window, retaining its independent registry lookup.
    fn new(config: WorldgenConfig, blocks: &'a BlockRegistry) -> Self {
        Self {
            generator: TerrainGenerator::new(config, blocks)
                .expect("valid survey pack"),
            blocks,
        }
    }

    /// Check the selected structure against the documented habitat, slope and material contracts.
    fn outcome(&self, cell: IVec2) -> &'static str {
        use RuinKind::*;
        let Self { generator, blocks } = self;
        let point = cell * GRID;
        let survey = generator
            .survey_ruin(point.x, point.y)
            .expect("shipped plans");
        assert_eq!(survey.anchor.div_euclid(IVec2::splat(GRID)), cell);
        let site = match survey.site {
            Err(RuinRejection::Spacing) => return "spacing",
            Err(RuinRejection::Unselected) => return "unselected",
            Err(RuinRejection::Obstructed) => return "clearance",
            Ok(site) => site,
        };
        let kind = site.kind.shape().0;
        let biome = generator.biome(site.center.x, site.center.z);
        let woods = matches!(biome, Biome::Forest | Biome::MixedForest);
        let grass = matches!(
            biome,
            Biome::Plains | Biome::Meadow | Biome::AlpineMeadow
        );
        assert!(match site.kind {
            Cottage => woods,
            Bridgehead => true,
            Watchtower | Chimney | Terrace => woods || grass,
            _ => grass,
        });
        if site.kind == Terrace {
            let ground = |v: i32| {
                let p = site.center.xz() + site.front * v;
                generator.surface_height(p.x, p.y)
            };
            assert!((2..=3).contains(&(ground(-4) - ground(4))));
            assert!((2..=3).contains(&(site.center.y - site.floor)));
        } else {
            assert!(site.center.y - site.floor <= 1);
        }
        for name in
            ["cobblestone", "mossy_cobblestone", "weathered_stone_bricks"]
        {
            let required = blocks.state_by_name(name).expect(name);
            assert!(
                site.blocks.iter().any(|&(_, id)| id == required),
                "at {}",
                site.center
            );
        }
        assert!(site.blocks.len() <= MAX_WRITES);
        let low = site
            .blocks
            .iter()
            .filter(|(p, _)| p.y < site.center.y)
            .count();
        println!(
            "SITE {} {kind} {} {} {} {} {} {low} {:?} {} {} {} {}",
            generator.config().seed,
            site.center.x,
            site.center.y,
            site.center.z,
            site.front.x,
            site.front.y,
            biome,
            cell.x,
            cell.y,
            site.right.x,
            site.right.y
        );
        kind
    }
}

/// The shipped meadow at this anchor fails the density draw before any foundation check.
#[test]
fn density_rejections_are_not_reported_as_failed_foundations() {
    let (rules, config) = pack();
    let survey = Survey::new(config, &rules.blocks.0);
    let cell = IVec2::splat(-32);
    assert_eq!(
        survey.generator.survey_ruin(-2048, -2048).unwrap().anchor,
        IVec2::new(-1998, -2038)
    );
    assert_eq!(survey.outcome(cell), "unselected");
}

/// Survey only coarse candidates. The window is in raw-anchor space so shifted
/// bridgeheads do not duplicate a candidate on the boundary of a region.
#[test]
#[ignore = "full 4096x4096 distribution across eight signed seeds"]
fn distribution() {
    let (rules, mut config) = pack();
    // Survey without a tile cache to cross-check the shipping path that borrows local columns.
    // Use the documented table order, independent of map iteration and rejection counts.
    let names = [
        "cottage",
        "bridgehead",
        "watchtower",
        "longhouse",
        "enclosure",
        "well",
        "gateway",
        "standing_stones",
        "terrace",
        "chimney",
    ];
    for (seed, expected) in [
        (i32::MIN, [40, 76, 37, 58, 24, 35, 33, 32, 23, 52]),
        (-1_980_697_397, [78, 39, 25, 27, 22, 20, 18, 17, 22, 53]),
        (-1, [61, 55, 34, 24, 15, 28, 25, 21, 41, 42]),
        (0, [59, 66, 44, 32, 28, 26, 23, 22, 38, 49]),
        (1, [37, 51, 21, 21, 13, 33, 17, 25, 28, 31]),
        (20_261_128, [45, 74, 33, 44, 24, 34, 13, 17, 45, 45]),
        (123_456_789, [43, 51, 37, 32, 18, 27, 28, 24, 26, 37]),
        (i32::MAX, [37, 45, 29, 26, 11, 21, 10, 12, 21, 34]),
    ] {
        config.seed = seed;
        let survey = Survey::new(config.clone(), &rules.blocks.0);
        let mut counts = BTreeMap::<&str, usize>::new();
        for z in -32..32 {
            for x in -32..32 {
                let kind = survey.outcome(IVec2::new(x, z));
                *counts.entry(kind).or_default() += 1;
            }
        }
        println!("TOTAL {seed} {counts:?}");
        assert_eq!(counts.values().sum::<usize>(), 4096);
        assert_eq!(names.map(|name| counts[name]), expected, "seed={seed}");
    }
}

/// Duplicate names must survive the test fixture and fail before either layout can win.
#[test]
fn layout_keys_must_be_unique_regardless_of_order() {
    use RuinKind::*;
    let (rules, config) = pack();
    let plans = config.ruins.unwrap();
    let [cottage, bridge, stones] = [Cottage, Bridgehead, StandingStones]
        .map(|kind| serde_json::to_string(&plans[&kind]).unwrap());
    // Inject raw members into a complete pack. A JSON Value would discard duplicates.
    let parse = |members: &str| {
        let raw = include_str!("../fixtures/flat.json").replacen(
            '{',
            &format!(r#"{{"ruins":{{{members}}},"#),
            1,
        );
        serde_json::from_str::<WorldgenConfig>(&raw)
    };
    let required = format!(r#""cottage":{cottage},"bridgehead":{bridge}"#);
    let optional = format!(r#""standing_stones":{stones}"#);
    for (name, members) in [
        ("cottage", format!(r#""cottage":[],{required}"#)),
        ("cottage", format!(r#"{required},"cottage":[]"#)),
        (
            "standing_stones",
            format!("{required},{optional},{optional}"),
        ),
    ] {
        let err = parse(&members).unwrap_err().to_string();
        assert!(err.contains("duplicate") && err.contains(name), "{err}");
    }
    let a = parse(&format!("{required},{optional}")).unwrap();
    let b = parse(&format!("{optional},{required}")).unwrap();
    assert_eq!(a, b);
    TerrainGenerator::new(a, &rules.blocks.0).expect("reordered plans");
}

/// Compile through the pack boundary, keeping an empty registry valid up to the first ruin role.
fn compile(
    plans: &RuinLayouts,
    blocks: &BlockRegistry,
) -> Result<TerrainGenerator, voxel_worldgen::WorldgenError> {
    let mut config: WorldgenConfig =
        serde_json::from_str(include_str!("../fixtures/flat.json"))
            .expect("flat fixture");
    config.ruins = Some(plans.clone());
    config.ores.clear();
    config.sea_level = None;
    config.blocks.water = None;
    // Air is the only built-in role guaranteed to exist even in an otherwise empty registry.
    for role in [
        &mut config.blocks.grass,
        &mut config.blocks.dirt,
        &mut config.blocks.stone,
        &mut config.blocks.sand,
        &mut config.blocks.snow,
    ] {
        *role = "air".parse().expect("air role");
    }
    TerrainGenerator::new(config, blocks)
}

/// Two-plan content still produces its original woodland site and never grows a meadow cottage.
#[test]
fn optional_layouts_preserve_the_two_plan_pack() {
    use RuinKind::*;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    serde_json::from_str::<RuinLayouts>(r#"{"unknown":[]}"#)
        .expect_err("unrecognized layouts must fail at the pack boundary");
    let plans = config.ruins.as_mut().unwrap();
    plans.retain(|&kind, _| matches!(kind, Cottage | Bridgehead));
    for required in [Cottage, Bridgehead] {
        let mut incomplete = plans.clone();
        incomplete.remove(&required);
        let error = compile(&incomplete, blocks).err().unwrap();
        assert!(error.to_string().contains(required.shape().0));
    }
    let generator = TerrainGenerator::new(config, blocks).unwrap();
    // These real plots draw a tower and a longhouse with all plans enabled.
    for (x, z, expected) in [(-516, -403, Some(Cottage)), (96, -182, None)] {
        let survey = generator.survey_ruin(x, z).unwrap();
        assert_eq!(survey.anchor, IVec2::new(x, z));
        assert_eq!(survey.site.ok().map(|site| site.kind), expected);
    }
}

/// Exercise every habitat and pin a replayable natural site per layout in the regular suite.
#[test]
fn shipped_seed_selects_all_ten_sites_without_flattening_their_foundations() {
    use RuinKind::*;
    let (rules, config) = pack();
    let generator =
        TerrainGenerator::new(config.clone(), &rules.blocks.0).unwrap();
    for (kind, x, z, expected, budget) in [
        (Cottage, 74, -88, 50, 53),
        (Bridgehead, 252, 83, 25, 36),
        (Watchtower, -516, -403, 98, 107),
        (Longhouse, 96, -182, 82, 96),
        (Enclosure, -136, -45, 60, 64),
        (Well, -544, -199, 44, 55),
        (Gateway, 255, -102, 45, 63),
        (StandingStones, 65, 186, 52, 55),
        (Terrace, 276, 283, 65, 104),
        (Chimney, 25, 190, 43, 45),
    ] {
        let site = generator
            .survey_ruin(x, z)
            .unwrap()
            .site
            .expect("natural site");
        assert_eq!((site.kind, site.center.xz()), (kind, IVec2::new(x, z)));
        // Count the text independently, reserving a footing even for a flat bridge deck.
        let rows = &config.ruins.as_ref().unwrap()[&kind];
        let maximum: usize = rows
            .iter()
            .flatten()
            .flat_map(|row| row.bytes())
            .map(|symbol| match symbol {
                b'.' | b'A' => 0,
                b'D' => 2,
                _ => 1,
            })
            .sum();
        assert_eq!(maximum, budget, "{kind:?}");
        assert_eq!(site.blocks.len(), expected, "{kind:?}");
        for (at, id) in site.blocks {
            assert!(at.y > generator.surface_height(at.x, at.z));
            let (pos, local) = ChunkPos::from_world(at);
            assert_eq!(
                generator.generate(pos).get(local),
                id,
                "{kind:?} at {at}"
            );
        }
    }
}

/// An interrupted header, missing pier, rotated beam or detached vine invalidates the whole plan.
#[test]
fn wide_openings_require_unbroken_headers_and_grounded_piers() {
    use RuinKind::*;
    let (rules, config) = pack();
    let plans = config.ruins.unwrap();
    let blocks = rules.blocks.0.as_ref();
    compile(&plans, blocks).expect("both shipped arch shoulders");
    // Keep both piers and the upper header intact, but hang a lone stone in mid-span.
    let mut gate = vec![vec![".........".to_owned(); 9]; 6];
    for layer in &mut gate[..3] {
        layer[4] = "..WAAAW..".into();
    }
    gate[3][4] = "..WAWAW..".into();
    gate[4][4] = "..WWWWW..".into();
    let mut changed = plans.clone();
    changed.insert(Gateway, gate);
    let error = compile(&changed, blocks)
        .err()
        .expect("a shoulder must touch a pier");
    assert!(error.to_string().contains("(4,3,4)"), "{error}");
    // A continuous lower lintel may span the center even with another course on top.
    changed.get_mut(&Gateway).unwrap()[3][4] = "..WWWWW..".into();
    compile(&changed, blocks).expect("continuous lower lintel");
    // A broken pier can invalidate a neighboring header before its own stack fails.
    for (kind, y, z, row, fault) in [
        (Gateway, 4, 4, "..RWWWW..", "(3,3,4): header"),
        (Gateway, 4, 4, "..WW.WW..", "(3,3,4): header"),
        (Gateway, 0, 4, "WWWVAAWWR", "(3,0,4): vine must"),
        (Gateway, 0, 4, "WWWAAVWWR", "(5,0,4): vine chain"),
        (Well, 4, 1, "...R...", "(3,4,2): header"),
        // A full-height opening must point to its last real layer, never padding.
        (Well, 4, 2, "...A...", "(3,4,2): header"),
        (Well, 4, 3, "...W...", "(3,4,2): header"),
        (Well, 1, 3, "...V...", "(3,1,3): vine chain"),
        (Well, 3, 3, "...A...", "(3,2,3): vine must"),
    ] {
        let mut bad = plans.clone();
        bad.get_mut(&kind).unwrap()[y][z] = row.to_owned();
        let error = compile(&bad, blocks).err().unwrap();
        assert!(error.to_string().contains(fault), "{error}");
    }
}

/// A missing role, forbidden symbol or unsupported course must fail pack compilation.
#[test]
fn materials_and_plans_are_checked_before_generation() {
    use voxel_block::RegistryBuilder;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let plans = config.ruins.take().unwrap();
    let minimal = TerrainGenerator::new(config, blocks).unwrap();
    assert!(minimal.survey_ruin(0, 0).is_none());
    let empty = RegistryBuilder::builder()
        .states(&Default::default())
        .data(&Default::default())
        .models(&Default::default())
        .textures(&Default::default())
        .tags(&Default::default())
        .build()
        .build()
        .unwrap();
    let missing = compile(&plans, &empty).err().unwrap();
    assert!(missing.to_string().contains("material C"));
    // Slabs are no longer construction materials. A vine bay needs a complete
    // lintel and solid piers on the correct axis, independent of optional debris.
    for (y, z, row, reason) in [
        (0, 0, "S......", "unknown symbol S at (0,0,0)"),
        (0, 0, "......", "7 by 7"),
        (0, 0, "Chest..", "unknown symbol"),
        (0, 1, "..VWW.G", "(1,1,1): missing support"),
        (0, 1, ".RVWW.G", "(1,1,1): missing support"),
        (1, 1, ".W.WW..", "(2,0,1): opening"),
        (2, 1, ".W.W...", "(2,2,1): header"),
        (2, 1, ".WZW...", "(2,2,1): header"),
        (2, 1, ".RWW...", "(2,2,1): header"),
        (2, 1, ".LWW...", "(1,2,1): stump"),
        (2, 1, ".WVW...", "(2,0,1): vine chain"),
        (2, 1, ".WAW...", "(2,0,1): vine must"),
    ] {
        let mut bad = plans.clone();
        bad.get_mut(&RuinKind::Cottage).unwrap()[y][z] = row.to_owned();
        let error = compile(&bad, blocks).err().unwrap();
        assert!(error.to_string().contains(reason), "{error}");
    }
    let mut bad = plans.clone();
    bad.get_mut(&RuinKind::Bridgehead).unwrap().pop();
    assert!(compile(&bad, blocks).is_err());
    let mut bad = plans;
    bad.get_mut(&RuinKind::Bridgehead).unwrap()[1].pop();
    assert!(compile(&bad, blocks).is_err());
}

/// Reject oversized plans before generation and keep footings restricted to the dry river deck.
#[test]
fn plan_budget_and_deck_footings_are_bounded() {
    let (rules, config) = pack();
    let mut plans = config.ruins.unwrap();
    let blocks = rules.blocks.0.as_ref();
    let mut rows = vec![vec!["...........".to_owned(); 11]; 6];
    plans.insert(RuinKind::Longhouse, rows.clone());
    let empty = compile(&plans, blocks).err().unwrap();
    assert!(empty.to_string().contains("1..=128"));
    // A full first course leaves seven places under the larger per-site limit.
    rows[0].fill("WWWWWWWWWWW".to_owned());
    rows[1][0] = "WWWWWWW....".to_owned();
    plans.insert(RuinKind::Longhouse, rows.clone());
    compile(&plans, blocks).expect("exactly 128 writes");
    rows[1][0] = "WWWWWWWR...".to_owned();
    plans.insert(RuinKind::Longhouse, rows.clone());
    let overflow = compile(&plans, blocks).err().unwrap();
    assert!(overflow.to_string().contains("1..=128"));
    rows[1][0] = "...........".to_owned();
    rows[0][0] = "DDDDDDDDDDD".to_owned();
    plans.insert(RuinKind::Longhouse, rows);
    assert!(compile(&plans, blocks).is_err());
}

impl Survey<'_> {
    /// Compare all emitted blocks to the uncompiled ASCII layers, in the site's actual terrain.
    fn check_slope(&self, site: &RuinSite) {
        let Self { generator, blocks } = self;
        let rows = generator
            .config()
            .ruins
            .as_ref()
            .and_then(|plans| plans.get(&site.kind))
            .expect("selected plan");
        let ground_layer = rows.first().expect("foundation layer");
        let radius = (ground_layer.len() / 2) as i32;
        assert_eq!(site.front.dot(site.right), 0);
        let mut cells = BTreeMap::new();
        let mut chunks = BTreeMap::new();
        // Load the cuts in reverse coordinate order, independently of the complete-site preview.
        let mut slices: BTreeSet<_> = site
            .blocks
            .iter()
            .map(|(p, _)| ChunkPos::from_world(*p).0)
            .collect();
        while let Some(pos) = slices.pop_last() {
            chunks.insert(pos, generator.generate(pos));
        }
        for &(point, id) in &site.blocks {
            let (pos, local) = ChunkPos::from_world(point);
            assert_eq!(
                chunks.get(&pos).expect("generated slice").get(local),
                id,
                "split at {point}"
            );
            assert!(cells.insert(point.to_array(), id).is_none());
        }
        let material = |name| blocks.state_by_name(name).expect(name);
        let cobble = material("cobblestone");
        let walls = [
            material("mossy_cobblestone"),
            material("weathered_stone_bricks"),
        ];
        let beam = material(if site.front.x == 0 {
            "oak_log[axis=z]"
        } else {
            "oak_log[axis=x]"
        });
        for required in [cobble, walls[0], walls[1]] {
            assert!(cells.values().any(|&id| id == required));
        }
        for (v, row) in ground_layer.iter().enumerate() {
            for (u, bottom) in row.bytes().enumerate() {
                let p = site.center.xz()
                    + site.right * (u as i32 - radius)
                    + site.front * (v as i32 - radius);
                let ground = generator.surface_height(p.x, p.y);
                let base = match bottom {
                    b'W' | b'V' | b'A' => site.floor,
                    b'D' => site.center.y,
                    _ => ground + 1,
                };
                if bottom == b'D' && ground + 1 < base {
                    assert_eq!(
                        cells.remove(&[p.x, ground + 1, p.y]),
                        Some(cobble)
                    );
                }
                let symbol_at = |lines: &[String]| {
                    *lines
                        .get(v)
                        .and_then(|line| line.as_bytes().get(u))
                        .expect("rectangular plan")
                };
                for (layer, lines) in rows.iter().enumerate() {
                    let y = base + layer as i32;
                    let id = cells.remove(&[p.x, y, p.y]);
                    let symbol = symbol_at(lines);
                    if y <= ground || matches!(symbol, b'.' | b'A') {
                        assert_eq!(id, None);
                        continue;
                    }
                    if matches!(symbol, b'G' | b'R') && id.is_none() {
                        continue;
                    }
                    let id = id.expect("missing structural block");
                    match symbol {
                        b'W' => assert!(walls.contains(&id)),
                        b'R' | b'C' => assert_eq!(id, cobble),
                        b'L' => assert_eq!(id, material("oak_log[axis=y]")),
                        b'P' | b'D' => assert_eq!(id, material("oak_planks")),
                        b'Z' => assert_eq!(id, beam),
                        b'G' => assert!(
                            [material("tall_grass"), material("fern")]
                                .contains(&id)
                        ),
                        b'V' => {
                            // Count exposed links independently of the compiled stack order.
                            let links = rows
                                .iter()
                                .enumerate()
                                .filter(|(n, layer)| {
                                    base + *n as i32 > ground
                                        && symbol_at(layer) == b'V'
                                })
                                .count();
                            assert_eq!(
                                id,
                                material(if links == 2 {
                                    "veloren_flora[source_sprite=Liana]"
                                } else {
                                    "veloren_flora[source_sprite=EnsnaringVines]"
                                })
                            );
                        },
                        _ => unreachable!(
                            "invalid symbol in validated layout {symbol}"
                        ),
                    }
                }
            }
        }
        assert!(cells.is_empty(), "unexpected writes at {}", site.center);
    }
}

/// Every plan must survive all four rotations and both reflections on real signed terrain.
#[test]
fn rotations_preserve_breaches_burial_beams_and_grounded_debris() {
    let (rules, mut config) = pack();
    let mut variants = BTreeSet::new();
    let mut sloped = BTreeSet::new();
    // Thirteen surveyed 512x512 windows cover all 80 combinations in TERRAIN_REVISION 14.
    for (seed, rx, rz) in [
        (20_261_128, 2, -4),
        (20_261_128, 0, -4),
        (0, 1, -1),
        (-1, 3, -3),
        (1, -1, -4),
        (123_456_789, -1, -4),
        (i32::MAX, -1, -2),
        (-1_980_697_397, -2, -2),
        (i32::MIN, 1, -2),
        (i32::MAX, -3, -4),
        (i32::MIN, 3, -3),
        (123_456_789, -3, -4),
        (1, -2, -4),
    ] {
        config.seed = seed;
        let window = Survey::new(config.clone(), &rules.blocks.0);
        for z in 0..8 {
            for x in 0..8 {
                let survey = window
                    .generator
                    .survey_ruin((rx * 8 + x) * GRID, (rz * 8 + z) * GRID)
                    .unwrap();
                let Ok(site) = survey.site else { continue };
                window.check_slope(&site);
                variants.insert((
                    site.kind,
                    site.front.to_array(),
                    site.right.to_array(),
                ));
                if site.floor != site.center.y {
                    sloped.insert(site.kind);
                }
            }
        }
    }
    assert_eq!(
        variants.len(),
        80,
        "both flanks in all four rotations per layout"
    );
    assert_eq!(sloped.len(), 10, "every layout must encounter burial");
}

/// A flora-free pack keeps the same masonry and gaps without writing air over the soil.
#[test]
fn optional_plants_can_be_omitted_without_changing_the_structure() {
    let (rules, mut config) = pack();
    config.seed = 147_486;
    let blocks = rules.blocks.0.as_ref();
    let writes = |config: &WorldgenConfig| {
        TerrainGenerator::new(config.clone(), blocks)
            .unwrap()
            .survey_ruin(-2, -2)
            .unwrap()
            .site
            .unwrap()
            .blocks
    };
    let decorated = writes(&config);
    let structural: Vec<_> = decorated
        .iter()
        .copied()
        .filter(|(_, id)| blocks.state(*id).solid)
        .collect();
    assert!(!structural.is_empty() && structural.len() < decorated.len());
    config.blocks.flora = None;
    assert_eq!(writes(&config), structural);
}

/// A blocked bridge must keep its chosen bank until the whole site is vetoed on both tiles.
#[test]
fn bridge_clearance_reuses_scatter_without_rerolling_the_landing() {
    use std::{fs, path::Path};
    use voxel_assets::ContentRules;
    // Make ground cover non-replaceable through a real content tag, never by patching a compiled table.
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
    let copy = std::env::temp_dir()
        .join(format!("voxel-bridge-{}", std::process::id()));
    fs::create_dir(&copy).unwrap();
    let mut directories = vec![root.clone()];
    while let Some(dir) = directories.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let source = entry.unwrap().path();
            let destination = copy.join(source.strip_prefix(&root).unwrap());
            if source.is_dir() {
                fs::create_dir(destination).unwrap();
                directories.push(source);
            } else {
                fs::copy(source, destination).unwrap();
            }
        }
    }
    fs::write(
        copy.join("data/horizon/tags/block/replaceable.json"),
        r#"{"values":[]}"#,
    )
    .unwrap();
    let custom = ContentRules::load_dir(&copy);
    fs::remove_dir_all(&copy).unwrap();
    let custom = custom.unwrap();
    let (rules, config) = pack();
    let center = IVec2::new(-52_735, 148_481);
    let control =
        TerrainGenerator::new(config.clone(), &rules.blocks.0).unwrap();
    let survey = control.survey_ruin(-52_737, center.y).unwrap();
    let site = survey.site.unwrap();
    assert_eq!(site.kind, RuinKind::Bridgehead);
    assert_eq!((site.center.xz(), site.front), (center, IVec2::X));
    let mut bare = config.clone();
    bare.ruins = None;
    let blocks = &custom.blocks.0;
    let natural = TerrainGenerator::new(bare, blocks).unwrap();
    let reed = blocks
        .state_by_name("veloren_flora[source_sprite=Reed]")
        .unwrap();
    let grass = blocks
        .state_by_name("veloren_flora[source_sprite=MediumGrass]")
        .unwrap();
    let mut scatter = BTreeMap::new();
    for x in center.x - 2..=center.x + 2 {
        for z in center.y - 2..=center.y + 2 {
            let at = IVec3::new(x, natural.surface_height(x, z) + 1, z);
            let (pos, local) = ChunkPos::from_world(at);
            let id = natural.generate(pos).get(local);
            if id != BlockId::AIR {
                scatter.insert([x, z], id);
            }
        }
    }
    assert_eq!(scatter.get(&[-52_733, 148_480]), Some(&reed));
    assert!(scatter.values().any(|&id| id == grass));
    assert!(!blocks.placement_target(reed) && !blocks.placement_target(grass));
    for clear in [false, true] {
        let mut plans = config.clone();
        if clear {
            // Turn the rubble above that reed into optional greenery. The existing grass
            // under the other optional plant must also survive this non-replaceable pack.
            plans
                .ruins
                .as_mut()
                .unwrap()
                .get_mut(&RuinKind::Bridgehead)
                .unwrap()[0][4] = "CGD.L".into();
        }
        let generator = TerrainGenerator::new(plans, blocks).unwrap();
        let result = generator
            .survey_ruin(survey.anchor.x, survey.anchor.y)
            .unwrap()
            .site;
        if clear {
            let chosen = result.unwrap();
            assert_eq!(
                (chosen.kind, chosen.center, chosen.front),
                (site.kind, site.center, site.front)
            );
        } else {
            assert_eq!(result.unwrap_err(), RuinRejection::Obstructed);
        }
        for x in [-52_768, -52_736] {
            // Compare the slice holding the deck on both sides of the region seam.
            let pos =
                ChunkPos::from_world(IVec3::new(x, site.center.y, 148_480)).0;
            assert_eq!(
                generator.generate(pos) != natural.generate(pos),
                clear,
                "at {x}, scatter={scatter:?}"
            );
        }
    }
}

/// Pin every course of natural seven-block piers on both sides of the shade boundary.
#[test]
fn wall_weathering_preserves_seeded_courses_and_fixed_caps() {
    let (rules, config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let generator = TerrainGenerator::new(config, blocks).unwrap();
    let moss = blocks.state_by_name("mossy_cobblestone").unwrap();
    let brick = blocks.state_by_name("weathered_stone_bricks").unwrap();
    // These chimney and tower columns include both fixed ends and all five random courses.
    for (foot, expected) in [
        (
            IVec3::new(27, 143, 190),
            [moss, moss, brick, brick, moss, brick, brick],
        ),
        (
            IVec3::new(-513, 143, -404),
            [moss, brick, brick, moss, brick, brick, brick],
        ),
        (
            IVec3::new(-513, 143, -402),
            [moss, brick, brick, brick, brick, brick, brick],
        ),
    ] {
        let slice = generator.generate(ChunkPos::from_world(foot).0);
        let actual = std::array::from_fn(|y| {
            slice.get(ChunkPos::from_world(foot + IVec3::Y * y as i32).1)
        });
        assert_eq!(actual, expected, "{foot}");
    }
}

/// A bridge requires at least two wet front cells, another row, and low fall.
#[test]
fn water_metadata_alone_does_not_make_a_landing() {
    let river = |level| TerrainSurface {
        ground: 99,
        water: Some((WaterBody::River, level)),
    };
    let dry = TerrainSurface {
        ground: 99,
        water: None,
    };
    let wet = river(100);
    assert_eq!(wet.landing_level(river(101), [dry, wet]), Some(100));
    assert_eq!(wet.landing_level(river(102), [wet, wet]), None);
    assert_eq!(wet.landing_level(dry, [wet, wet]), None);
    assert_eq!(wet.landing_level(wet, [dry, dry]), None);
    for invalid in [
        dry,
        river(99),
        river(98),
        TerrainSurface {
            ground: 90,
            water: Some((WaterBody::Lake, 100)),
        },
        TerrainSurface {
            ground: 90,
            water: Some((WaterBody::Ocean, 100)),
        },
    ] {
        assert_eq!(invalid.landing_level(wet, [wet, wet]), None);
        assert_eq!(wet.landing_level(invalid, [wet, wet]), None);
        assert_eq!(wet.landing_level(wet, [invalid, dry]), None);
    }
}

/// Real merged passages may meet the bottom support cell but must never carve it.
#[test]
fn shallowest_cave_roofs_leave_all_three_foundation_cells_intact() {
    let (rules, _) = pack();
    let mut config: WorldgenConfig =
        serde_json::from_str(include_str!("../fixtures/flat.json"))
            .expect("flat fixture");
    // Lower a dry plain into the upper tunnel network so the depth clamp is exercised.
    // TERRAIN_REVISION 14 halves the old 50-block drop below the dry datum.
    config.sea_level = None;
    config.height_spline = vec![[0., -25.]];
    config.cave_min_depth = 0;
    config.cave_threshold = 1.;
    let generator =
        TerrainGenerator::new(config.clone(), &rules.blocks.0).unwrap();
    config.cave_threshold = 0.;
    let intact = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let ground = WorldgenConfig::DRY_DATUM - 25;
    let pos = ChunkPos::from_world(IVec3::new(0, ground, 0)).0;
    let chunk = generator.generate(pos);
    let baseline = intact.generate(pos);
    let mut reached_limit = false;
    for dz in 0..Chunk::SIZE {
        for dx in 0..Chunk::SIZE {
            let (x, z) = (pos.origin().x + dx, pos.origin().z + dz);
            let ground = generator.surface_height(x, z);
            // Contrast an actual carved cell immediately under the foundation with a cave-free slice.
            for y in ground - 3..=ground {
                let (owner, local) = ChunkPos::from_world(IVec3::new(x, y, z));
                assert_eq!(owner, pos);
                if y == ground - 3 {
                    reached_limit |= chunk.get(local) == BlockId::AIR
                        && baseline.get(local) != BlockId::AIR;
                } else {
                    assert_eq!(
                        chunk.get(local),
                        baseline.get(local),
                        "{x}, {y}, {z}"
                    );
                    assert!(rules.blocks.0.state(chunk.get(local)).solid);
                }
            }
        }
    }
    assert!(reached_limit, "the roof clamp must have a boundary case");
}

/// Soil, rock and the surface must all be solid under a site, including its empty cells.
#[test]
fn foundations_require_two_intact_subsurface_cells() {
    let (rules, mut config) = pack();
    config.seed = 147486;
    // Only single-rock packs use blocks.stone underneath the shallow forest soil.
    config.ores.clear();
    config.geology = None;
    // The forest's extra soil layer puts grass, earth and then rock under this cottage.
    config.dirt_depth = 0;
    let blocks = rules.blocks.0.as_ref();
    let generator = TerrainGenerator::new(config.clone(), blocks).unwrap();
    let site = generator.survey_ruin(-2, -2).unwrap().site.unwrap();
    assert_eq!(site.kind, RuinKind::Cottage);
    let h = generator.surface_height(-2, -2);
    for (depth, role) in [
        &config.blocks.grass,
        &config.blocks.dirt,
        &config.blocks.stone,
    ]
    .into_iter()
    .enumerate()
    {
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(-2, h - depth as i32, -2));
        let expected = blocks.default_state(blocks.block_by_id(role).unwrap());
        assert_eq!(generator.generate(pos).get(local), expected);
        // Resolve each faulty layer independently from a real non-solid pack role.
        let mut changed = config.clone();
        let material = match depth {
            0 => &mut changed.blocks.grass,
            1 => &mut changed.blocks.dirt,
            _ => &mut changed.blocks.stone,
        };
        *material = "tall_grass".parse().unwrap();
        let unsupported = TerrainGenerator::new(changed, blocks).unwrap();
        assert_eq!(
            unsupported.survey_ruin(-2, -2).unwrap().site.unwrap_err(),
            RuinRejection::Unselected
        );
    }
    // With just the two original plans, dry woodland draws always choose a cottage.
    config.ruins.as_mut().unwrap().retain(|kind, _| {
        matches!(kind, RuinKind::Cottage | RuinKind::Bridgehead)
    });
    let inland = TerrainGenerator::new(config, blocks).unwrap();
    for x in -16..16 {
        for z in -16..16 {
            let survey = inland.survey_ruin(x * GRID, z * GRID).unwrap();
            if matches!(survey.site, Err(RuinRejection::Spacing)) {
                continue;
            }
            let mut heights = Vec::new();
            for dx in -3..=3 {
                for dz in -3..=3 {
                    let p = survey.anchor + IVec2::new(dx, dz);
                    let (surface, biome) = inland.habitat_at(p.x, p.y);
                    if surface.water.is_none()
                        && matches!(biome, Biome::Forest | Biome::MixedForest)
                    {
                        heights.push(surface.ground);
                    }
                }
            }
            if heights.len() == 49
                && heights.iter().max().unwrap() - heights.iter().min().unwrap()
                    > 1
            {
                assert_eq!(survey.site.unwrap_err(), RuinRejection::Unselected);
                return;
            }
        }
    }
    panic!("no steep, dry forest anchor");
}

/// Compare a shifted, uncut natural site to eight independently requested slices.
/// All sites cross four regions, including the widest, tallest and steepest layouts.
#[test]
fn natural_sites_reassemble_across_region_corners_and_vertical_cuts() {
    use RuinKind::*;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let clues = super::indicators::states(&config, blocks);
    // Count only actual differences, including the optional plants on bare ground.
    for (seed, corner, center, kind, expected) in [
        (
            147_486,
            IVec3::new(0, 160, 0),
            IVec3::new(-2, 159, -2),
            Cottage,
            48,
        ),
        (
            20_261_128,
            IVec3::new(-52_736, 128, 148_480),
            IVec3::new(-52_735, 143, 148_481),
            Bridgehead,
            29,
        ),
        (
            20_261_128,
            IVec3::new(-38_912, 160, 512),
            IVec3::new(-38_912, 160, 515),
            Longhouse,
            78,
        ),
        (
            20_261_128,
            IVec3::new(-15_872, 160, -180_224),
            IVec3::new(-15_873, 156, -180_223),
            Watchtower,
            88,
        ),
        (
            20_261_128,
            IVec3::new(20_480, 256, 236_032),
            IVec3::new(20_482, 255, 236_034),
            Terrace,
            71,
        ),
    ] {
        let (_, radius, height) = kind.shape();
        let burial = if kind == Terrace { 3 } else { 1 };
        config.seed = seed;
        let origin = corner - IVec3::splat(16);
        let fresh = || TerrainGenerator::new(config.clone(), blocks).unwrap();
        // The bridge shifts across the seam. Query its original cell, before any slice is cached.
        let x = if kind == Bridgehead {
            corner.x - 1
        } else {
            center.x
        };
        let site = fresh().survey_ruin(x, center.z).unwrap().site.unwrap();
        assert_eq!((site.kind, site.center), (kind, center));
        let whole: BTreeMap<_, _> = site
            .blocks
            .iter()
            .map(|&(at, id)| (at.to_array(), id))
            .collect();
        assert_eq!(whole.len(), site.blocks.len());
        let sequential = fresh();
        let parallel = fresh();
        let mut bare = config.clone();
        bare.ruins = None;
        let natural = TerrainGenerator::new(bare.clone(), blocks).unwrap();
        // A nugget can hide an original plant. Read only dry G+1 cells from
        // this clue-free control, never its different underground materials.
        bare.geology = None;
        bare.ores.clear();
        let pristine = TerrainGenerator::new(bare, blocks).unwrap();
        let positions: [ChunkPos; 8] = std::array::from_fn(|i| {
            let offset = IVec3::new(
                i as i32 & 1,
                (i as i32 >> 1) & 1,
                (i as i32 >> 2) & 1,
            );
            ChunkPos::from_world(origin + offset * 16).0
        });
        let mut slices = BTreeMap::new();
        for pos in positions {
            slices.insert(pos, sequential.generate(pos));
        }
        std::thread::scope(|scope| {
            for pos in positions.into_iter().rev() {
                let original = &slices[&pos];
                let g = &parallel;
                scope.spawn(move || {
                    assert_eq!(g.generate(pos), *original, "{seed} {pos:?}")
                });
            }
        });
        assert_eq!(parallel.erosion_cache_stats().builds, 4);
        let mut changed = 0;
        let mut layers = [false; 2];
        for (pos, slice) in &slices {
            let baseline = natural.generate(*pos);
            let mut original = None;
            assert_eq!(slice.visuals(), baseline.visuals());
            slice.for_each_matching(
                |_| true,
                |local, id| {
                    let at = pos.origin() + local.as_ivec3();
                    let mut old = baseline.get(local);
                    let inside =
                        i64::from((at - center).xz().abs().max_element())
                            <= radius;
                    if inside && clues.contains(&old) {
                        assert_eq!(
                            at.y,
                            natural.surface_height(at.x, at.z) + 1
                        );
                        old = original
                            .get_or_insert_with(|| pristine.generate(*pos))
                            .get(local);
                    }
                    // A bare slice plus the independent, uncut structure must reproduce every voxel.
                    let expected =
                        whole.get(&at.to_array()).copied().unwrap_or(old);
                    assert_eq!(id, expected, "{seed} {at:?}");
                    if old != id {
                        assert!(
                            blocks.placement_target(old)
                                && blocks.state(old).fluid.is_none()
                        );
                        // Confirm every change stays inside the original dry footprint,
                        // and check the actual holder even across a vertical boundary.
                        let offset = at - center;
                        assert!(
                            i64::from(offset.xz().abs().max_element())
                                <= radius
                        );
                        assert!((-burial..height as i32).contains(&offset.y));
                        layers[usize::from(at.y >= corner.y)] = true;
                        assert!(at.y > natural.surface_height(at.x, at.z));
                        assert!(
                            !blocks.is_chest(id)
                                && !blocks.is_furnace(id)
                                && !blocks.is_crafting_table(id)
                        );
                        assert!(blocks.is_supported(id, |side| {
                            let (pos, local) =
                                ChunkPos::from_world(at + side.normal());
                            Some(slices[&pos].get(local))
                        }));
                        changed += 1;
                    }
                },
            );
        }
        assert_eq!(changed, expected, "{kind:?} seed {seed}");
        if kind != Bridgehead {
            assert_eq!(layers, [true; 2], "{kind:?} crosses the vertical seam");
        }
    }
}

/// Exercise both bounded caches without keeping an Arc to the original tile.
#[test]
#[ignore = "evict 1024 real tiles and 96 regional solves"]
fn regeneration_after_eviction_keeps_the_complete_site() {
    let (rules, mut config) = pack();
    config.seed = 147_486;
    let generator = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let at = ChunkPos::from_world(IVec3::new(-2, 159, -2)).0;
    let first = generator.generate(at);
    assert!(generator.resident_tile((-1, -1)).is_some());
    for index in 0..1024 {
        let pos = ChunkPos(IVec3::new(16 * (index / 10), 6, index % 10));
        generator.biome_tile(pos).unwrap();
    }
    assert!(generator.resident_tile((-1, -1)).is_none());
    let before = generator.erosion_cache_stats();
    assert_eq!(before.entries, 96);
    assert_eq!(first, generator.generate(at));
    let after = generator.erosion_cache_stats();
    assert_eq!(after.builds, before.builds + 1);
    println!("eviction {after:?}");
}

/// Extreme coordinates still allow the widened probe halo, but cannot host a clipped site.
#[test]
fn signed_world_edges_and_competing_raw_anchors_are_bounded() {
    let (rules, config) = pack();
    // These seeds put the actual raw anchor on each signed world corner, with no injected points.
    for (seed, x, z) in [
        (13292, i32::MIN, i32::MIN),
        (2293, i32::MIN, i32::MAX),
        (807, i32::MAX, i32::MIN),
        (978, i32::MAX, i32::MAX),
    ] {
        let mut edge = config.clone();
        edge.seed = seed;
        let generator =
            TerrainGenerator::new(edge.clone(), &rules.blocks.0).unwrap();
        let survey = generator.survey_ruin(x, z).unwrap();
        assert_eq!(survey.anchor, IVec2::new(x, z));
        assert_eq!(survey.site.unwrap_err(), RuinRejection::Unselected);
        edge.ruins = None;
        let bare = TerrainGenerator::new(edge, &rules.blocks.0).unwrap();
        let h = generator.surface_height(x, z);
        let pos = ChunkPos::from_world(IVec3::new(x, h + 1, z)).0;
        assert_eq!(generator.generate(pos), bare.generate(pos));
    }
    let generator = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let mut anchors = BTreeMap::new();
    for x in -17..=16 {
        for z in -17..=16 {
            let survey = generator.survey_ruin(x * GRID, z * GRID).unwrap();
            let a = survey.anchor;
            assert_eq!(a.div_euclid(IVec2::splat(GRID)), IVec2::new(x, z));
            anchors.insert(
                [x, z],
                (a, !matches!(survey.site, Err(RuinRejection::Spacing))),
            );
        }
    }
    let mut conflicts = 0;
    for x in -16..16 {
        for z in -16..16 {
            let (a, wins) = anchors[&[x, z]];
            if !wins {
                continue;
            }
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let (b, other_wins) = anchors[&[x + dx, z + dz]];
                    if (dx, dz) != (0, 0) && (a - b).abs().max_element() < 28 {
                        conflicts += 1;
                        assert!(!other_wins);
                    }
                }
            }
        }
    }
    assert!(conflicts > 50);
}

/// An uncut survey and all four local tile surveys must accept actual stone below a thin soil.
#[test]
fn geology_thin_foundations_match_on_and_off_tile() {
    let (rules, mut config) = pack();
    config.seed = 147486;
    config.ores.clear();
    config.dirt_depth = 0;
    // The fallback is intentionally non-solid. Using it for a single probe rejects this cottage.
    config.blocks.stone = "tall_grass".parse().unwrap();
    let blocks = rules.blocks.0.as_ref();
    let g = TerrainGenerator::new(config, blocks).unwrap();
    let site = g.survey_ruin(-2, -2).unwrap().site.unwrap();
    assert_eq!(site.kind, RuinKind::Cottage);
    let mut chunks = BTreeMap::new();
    let mut tiles = BTreeSet::new();
    for (p, state) in &site.blocks {
        let (pos, local) = ChunkPos::from_world(*p);
        tiles.insert(pos.0.xz().to_array());
        assert_eq!(
            chunks
                .entry(pos)
                .or_insert_with(|| g.generate(pos))
                .get(local),
            *state
        );
    }
    assert_eq!(tiles.len(), 4);
    let ground = g.surface_height(-2, -2);
    let (pos, local) = ChunkPos::from_world(IVec3::new(-2, ground - 2, -2));
    let rock = g.generate(pos).get(local);
    assert!(blocks.block_of(rock).name.path().ends_with("_raw"));
    assert!(blocks.state(rock).solid);
}

/// A natural bridgehead still accepts a dry beach where the old sand became gravel.
#[test]
fn geology_bridgehead_retains_its_dry_gravel_landing() {
    let (rules, mut config) = pack();
    config.ores.clear();
    let blocks = rules.blocks.0.as_ref();
    let layered = TerrainGenerator::new(config.clone(), blocks).unwrap();
    config.geology = None;
    let sand = TerrainGenerator::new(config, blocks).unwrap();
    let (x, z) = (1252, -1867);
    let site = layered.survey_ruin(x, z).unwrap().site.unwrap();
    let original = sand.survey_ruin(x, z).unwrap().site.unwrap();
    assert_eq!(site.kind, RuinKind::Bridgehead);
    assert_eq!(site.center, IVec3::new(x, 130, z));
    assert_eq!(site.blocks, original.blocks);
    let (terrain, biome) = layered.habitat_at(x, z);
    assert_eq!((biome, terrain.water), (Biome::Beach, None));
    let (pos, local) = ChunkPos::from_world(IVec3::new(x, terrain.ground, z));
    let chunk = layered.generate(pos);
    assert!(
        blocks
            .block_of(chunk.get(local))
            .name
            .path()
            .ends_with("_gravel")
    );
    assert_eq!(
        blocks.block_of(sand.generate(pos).get(local)).name.path(),
        "veloren_sand"
    );
    for (at, id) in site.blocks {
        let (owner, cell) = ChunkPos::from_world(at);
        assert_eq!(owner, pos);
        assert_eq!(chunk.get(cell), id);
    }
}
