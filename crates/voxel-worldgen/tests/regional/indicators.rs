//! Surface indicators must agree with both generated geology and actual harvest bindings.
use super::pack;
use glam::IVec3;
use std::collections::{BTreeMap, BTreeSet};
use voxel_assets::ContentRules;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::ChunkPos;
use voxel_worldgen::{Rock, TerrainGenerator, WorldgenConfig};

/// Resolve the exact shipped clues without accepting other loose items or legacy sprites.
pub(super) fn states(
    config: &WorldgenConfig,
    blocks: &BlockRegistry,
) -> BTreeSet<BlockId> {
    let loose = Rock::ALL.map(|rock| {
        blocks
            .state_by_name(&format!("loose_{}", rock.key()))
            .expect("loose rock")
    });
    let nuggets = config
        .ores
        .iter()
        .filter_map(|ore| ore.nugget.as_ref())
        .map(|name| {
            blocks
                .default_state(blocks.block_by_id(name).expect("metal nugget"))
        });
    loose.into_iter().chain(nuggets).collect()
}

/// A custom top layer must change the generated loose block and the item harvested from it.
#[test]
fn loose_top_overrides_drop_pebbles() {
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let items = rules.items.0.as_ref();
    config.ores.clear();
    config.tree_chance = 0.;
    config.blocks.flora = None;
    config.ruins = None;
    config.cave_threshold = 0.;
    let drop_names = [Rock::Slate, Rock::Granite].map(|rock| {
        let geology = config.geology.as_mut().unwrap();
        geology.indicators.loose_one_in = 1;
        geology.top_thickness = [256; 2];
        for sequence in geology
            .basin
            .iter_mut()
            .chain(&mut geology.craton)
            .chain(&mut geology.mountain)
        {
            sequence[0] = rock;
        }
        let terrain = TerrainGenerator::new(config.clone(), blocks).unwrap();
        let (x, z) = (-5120, -5120);
        let surface = terrain.surface_at(x, z);
        assert!(surface.water.is_none());
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(x, surface.ground + 1, z));
        let loose = terrain.generate(pos).get(local);
        assert_eq!(
            blocks.block_of(loose).name.path(),
            format!("loose_{}", rock.key())
        );
        let drop = items.block_drop(loose).expect("one pebble");
        items.get(drop).unwrap().name.path()
    });
    assert_eq!(drop_names, ["slate_pebble", "granite_pebble"]);
    // The same bare site must be empty with an unsupported grass role or
    // when a single-stone pack omits geology altogether.
    let mut unsupported = config.clone();
    unsupported.blocks.grass = "horizon:tall_grass".parse().unwrap();
    config.geology = None;
    for settings in [unsupported, config] {
        let terrain = TerrainGenerator::new(settings, blocks).unwrap();
        let y = terrain.surface_height(-5120, -5120);
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(-5120, y + 1, -5120));
        assert_eq!(terrain.generate(pos).get(local), BlockId::AIR);
    }
}

/// A single-layer ore field gives each real ore column exactly one possible owner.
#[derive(typed_builder::TypedBuilder)]
struct Sample {
    eligible: BTreeSet<[i32; 2]>,
    sampled: BTreeSet<[i32; 2]>,
    retained: BTreeSet<[i32; 2]>,
    arrivals: std::collections::BTreeMap<[i32; 2], usize>,
}

impl Sample {
    const TILES: i32 = 14;

    /// Count only destinations in the measured square, while ranking full veins beyond it.
    fn inside(p: [i32; 2]) -> bool {
        p.into_iter().all(|v| (0..Self::TILES * 32).contains(&v))
    }
}

impl From<&TerrainGenerator> for Sample {
    /// Enumerate the Y=143 plane directly, without the tile index, winner or production ranks.
    fn from(g: &TerrainGenerator) -> Self {
        use glam::Vec3;
        let mut eligible = BTreeSet::new();
        let mut sampled = BTreeSet::new();
        let mut retained = BTreeSet::new();
        let mut arrivals = std::collections::BTreeMap::new();
        let (mut inbound, mut outbound) = (0, 0);
        let offsets: Vec<_> = (-3..=3)
            .flat_map(|z| (-3..=3).map(move |x| [x, z]))
            .filter(|[x, z]| (1..=9).contains(&(x * x + z * z)))
            .collect();
        // A destination can depend on a center 17 cells outside, a source 31
        // outside and another competing center 45 outside. Include three 16-cell rings.
        let origins = -3..Self::TILES * 2 + 3;
        for qz in origins.clone() {
            for qx in origins.clone() {
                let h = |k: u64| g.animal_sample([qx, qz], (1302 << 32) | k);
                let center = [
                    16 * qx + (h(1) % 16) as i32,
                    16 * qz + (h(2) % 16) as i32,
                ];
                let lobes = [4, 7, 10].map(|k| {
                    Vec3::from_array(
                        [k, k + 1, k + 2]
                            .map(|j| (h(j) >> 40) as f32 / 16_777_216. - 0.5),
                    )
                });
                let mut rank = Vec::new();
                for dz in -14..=14 {
                    for dx in -14..=14 {
                        let at =
                            Vec3::new(dx as f32 / 14., 0., dz as f32 / 14.);
                        let mut strength =
                            (1. - at.length_squared() / 0.64).max(0.);
                        for lobe in lobes {
                            strength +=
                                (1. - 4. * at.distance_squared(lobe)).max(0.);
                        }
                        let [x, z] = [center[0] + dx, center[1] + dz];
                        // All fields have density one. First insertion in signed Z/X order wins.
                        if strength >= 0.4
                            && eligible.insert([x, z])
                            && g.animal_sample([x, z], h(14)).is_multiple_of(14)
                        {
                            sampled.insert([x, z]);
                            rank.push((g.animal_sample([x, z], h(15)), z, x));
                        }
                    }
                }
                rank.sort_unstable();
                for (_, z, x) in rank.into_iter().take(12) {
                    retained.insert([x, z]);
                    let ticket = g.animal_sample([x, z], h(16));
                    let [dx, dz] = if ticket & 1 == 0 {
                        [0, 0]
                    } else {
                        *offsets
                            .get(((ticket >> 1) % 28) as usize)
                            .expect("radius-three disc")
                    };
                    let target = [x + dx, z + dz];
                    if Self::inside(target) {
                        *arrivals.entry(target).or_default() += 1;
                        inbound += usize::from(!Self::inside([x, z]));
                    } else {
                        outbound += usize::from(Self::inside([x, z]));
                    }
                }
            }
        }
        for points in [&mut eligible, &mut sampled, &mut retained] {
            points.retain(|&p| Self::inside(p));
        }
        // Separate boundary transport from collisions at the same destination.
        assert_eq!(
            retained.len() + inbound,
            arrivals.values().sum::<usize>() + outbound
        );
        println!("boundary inbound={inbound}, outbound={outbound}");
        Self::builder()
            .eligible(eligible)
            .sampled(sampled)
            .retained(retained)
            .arrivals(arrivals)
            .build()
    }
}

/// Compare raw rolls, whole-body caps and actual destinations without vegetation or water loss.
#[test]
#[ignore = "compare four 448x448 generated surfaces with an independent origin scan"]
fn indicator_sampling_rates() {
    use voxel_chunk::LocalPos;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    config.seed = 61_272;
    // Keep the flat ground at 159, so the ore plane stays at Y=143.
    config.height_spline = vec![[0., 159. - config.sea_level.unwrap() as f32]];
    config.continent_frequency = 0.;
    config.mountain_frequency = 0.;
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.tree_chance = 0.;
    config.cave_threshold = 0.;
    config.blocks.flora = None;
    config.ruins = None;
    let geology = config.geology.as_mut().unwrap();
    geology.basin = [[Rock::Limestone; 3]; 3];
    geology.craton = [[Rock::Limestone; 3]; 2];
    config.ores.retain(|o| o.salt == 1302);
    let w = config
        .ores
        .first_mut()
        .unwrap()
        .windows
        .first_mut()
        .unwrap();
    w.min_depth = 16;
    w.max_depth = 16;
    w.half_height = Some(1);
    w.density = 1.;
    w.rarity = 1;
    w.size = 14;
    let full = TerrainGenerator::new(config.clone(), blocks).unwrap();
    let reference = Sample::from(&full);
    config.geology.as_mut().unwrap().indicators.offset = 0;
    let capped = TerrainGenerator::new(config.clone(), blocks).unwrap();
    config.geology.as_mut().unwrap().indicators.cap = u32::MAX;
    let uncapped = TerrainGenerator::new(config.clone(), blocks).unwrap();
    config.ores.clear();
    let stones = TerrainGenerator::new(config, blocks).unwrap();
    let metal = blocks
        .state_by_name("ore_malachite[host=limestone]")
        .unwrap();
    let nugget = blocks.state_by_name("ground_malachite_nugget").unwrap();
    let loose = blocks.state_by_name("loose_limestone").unwrap();
    let (mut eligible, mut sampled, mut kept, mut landed) = (0, 0, 0, 0);
    let (mut total, mut pebbles, mut visible) = (0, 0, 0);
    for z in 0..Sample::TILES {
        for x in 0..Sample::TILES {
            let pos = ChunkPos(IVec3::new(x, 5, z));
            let [actual, limited, rolls, bare] =
                [&full, &capped, &uncapped, &stones].map(|g| g.generate(pos));
            let ore = full.generate(ChunkPos(IVec3::new(x, 4, z)));
            for i in 0..1024 {
                let site = LocalPos::from_index(i).unwrap();
                let at = pos.origin() + site.as_ivec3();
                let p = [at.x, at.z];
                let surface = full.surface_at(at.x, at.z);
                assert_eq!((surface.ground, surface.water), (159, None));
                let real = ore
                    .get(LocalPos::from_index(15 * 1024 + i).unwrap())
                    == metal;
                assert_eq!(real, reference.eligible.contains(&p), "ore {p:?}");
                let roll = rolls.get(site) == nugget;
                let retained = limited.get(site) == nugget;
                let landed_here = actual.get(site) == nugget;
                assert_eq!(roll, reference.sampled.contains(&p), "roll {p:?}");
                assert_eq!(
                    retained,
                    reference.retained.contains(&p),
                    "cap {p:?}"
                );
                assert_eq!(
                    landed_here,
                    reference.arrivals.contains_key(&p),
                    "target {p:?}"
                );
                let stone = full.animal_sample(p, 806).is_multiple_of(160);
                let base = if stone { loose } else { BlockId::AIR };
                assert_eq!(bare.get(site), base, "pebble {p:?}");
                assert_eq!(
                    actual.get(site),
                    if landed_here { nugget } else { base }
                );
                eligible += usize::from(real);
                sampled += usize::from(roll);
                kept += usize::from(retained);
                landed += usize::from(landed_here);
                total += 1;
                pebbles += usize::from(bare.get(site) == loose);
                visible += usize::from(actual.get(site) == loose);
            }
        }
    }
    for (name, n, count, denominator) in [
        ("nugget", eligible, sampled, 14.),
        ("loose", total, pebbles, 160.),
    ] {
        assert!(n >= 100_000);
        let p = 1. / denominator;
        let mean = n as f64 * p;
        let tolerance = 5. * (mean * (1. - p)).sqrt();
        println!(
            "{name}: N={n}, count={count}, rate={:.8}, mean={mean:.3}, tolerance={tolerance:.3}",
            count as f64 / n as f64
        );
        assert!((count as f64 - mean).abs() <= tolerance, "{name}");
    }
    let arrivals: usize = reference.arrivals.values().sum();
    assert!(sampled > kept && arrivals > landed && pebbles > visible);
    println!(
        "cap_removed={}, retained={kept}, arrivals={arrivals}, collisions={}, placed={landed}, pebbles_displaced={}, visible_pebbles={visible}",
        sampled - kept,
        arrivals - landed,
        pebbles - visible
    );
}

/// All nine loose rocks occur on the shipped seed. Two valleys and two canyon bands
/// specifically cut through the top province rock before reaching the sampled stone.
#[test]
fn natural_pebbles_match_the_first_unmined_rock() {
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let terrain = TerrainGenerator::new(config.clone(), blocks).unwrap();
    config.cave_threshold = 0.;
    config.ores.clear();
    let unmined = TerrainGenerator::new(config, blocks).unwrap();
    for (x, z, raw_y, rock) in [
        // TERRAIN_REVISION 14 sites on the shipped seed.
        (-996, -1021, 137, "shale"),
        (-660, -1016, 132, "limestone"),
        (348, -903, 136, "marble"),
        (-148, 21, 134, "sandstone"),
        (968, -903, 170, "gneiss"),
        (1013, -663, 209, "basalt"),
        (-683, -4, 179, "andesite"),
        // The first two sites have 48 layers of terracotta. The last two
        // are grass-covered valleys below the shale and marble interfaces.
        (-858, -1023, 100, "slate"),
        (-113, -664, 93, "granite"),
        (1464, -1356, 134, "slate"),
        (1239, 80, 174, "granite"),
    ] {
        let surface = terrain.surface_at(x, z);
        assert!(surface.water.is_none());
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(x, surface.ground + 1, z));
        let loose = terrain.generate(pos).get(local);
        assert_eq!(blocks.block_of(loose).name.path(), format!("loose_{rock}"));
        let mut slices = std::collections::BTreeMap::new();
        let first = (raw_y..=surface.ground).rev().find_map(|y| {
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            let id = slices
                .entry(pos)
                .or_insert_with(|| unmined.generate(pos))
                .get(local);
            blocks
                .block_of(id)
                .name
                .path()
                .strip_suffix("_raw")
                .map(|host| (y, host))
        });
        assert_eq!(first, Some((raw_y, rock)), "at {x}, {z}");
    }
}

/// Force both rolls at the source so every shallow malachite column tests its own support.
fn dense_malachite() -> (ContentRules, WorldgenConfig) {
    let (rules, mut config) = pack();
    config.seed = 20_261_128;
    config.ruins = None;
    let geology = config.geology.as_mut().expect("shipped geology");
    geology.basin = [[Rock::Limestone; 3]; 3];
    geology.craton = [[Rock::Limestone; 3]; 2];
    geology.mountain = [[Rock::Limestone; 3]; 2];
    geology.indicators.one_in = 1;
    geology.indicators.offset = 0;
    geology.indicators.cap = 1024;
    geology.indicators.loose_one_in = 1;
    config.ores.retain(|o| o.salt == 1302);
    let w = config
        .ores
        .first_mut()
        .and_then(|ore| ore.windows.first_mut())
        .expect("malachite window");
    w.min_depth = 12;
    w.max_depth = 20;
    // A 29 by 29 bounding box cannot exhaust the cap of 1024.
    w.size = 14;
    w.density = 1.;
    w.rarity = 1;
    (rules, config)
}

/// Count actual support and clue pairs only above dry columns with buried ore in range.
fn malachite_landings(
    mut config: WorldgenConfig,
    blocks: &BlockRegistry,
) -> BTreeMap<(&str, &str), usize> {
    config.tree_chance = 0.;
    config.blocks.flora = None;
    config.cave_threshold = 0.;
    // Only ore within the configured clue depth may mark its column.
    let reach = config.geology.as_ref().expect("geology").indicators.depth;
    let terrain =
        TerrainGenerator::new(config, blocks).expect("landing fixture");
    let ore = blocks
        .state_by_name("ore_malachite[host=limestone]")
        .expect("limestone-hosted malachite");
    let mut chunks = BTreeMap::new();
    let mut read = |x, y, z| {
        let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
        chunks
            .entry(pos)
            .or_insert_with(|| terrain.generate(pos))
            .get(local)
    };
    let mut counts = BTreeMap::new();
    for (x0, z0) in [(2880, -896), (-2528, -4704), (-5120, -5120)] {
        for z in z0..z0 + 32 {
            for x in x0..x0 + 32 {
                let surface = terrain.surface_at(x, z);
                let y = surface.ground;
                // Exclude the top itself so a cover bound to ore cannot qualify its own column.
                if surface.water.is_some()
                    || !(1..=reach).any(|d| read(x, y - d, z) == ore)
                {
                    continue;
                }
                let top = blocks.block_of(read(x, y, z)).name.path();
                let clue = blocks.block_of(read(x, y + 1, z)).name.path();
                *counts.entry((top, clue)).or_default() += 1;
            }
        }
    }
    println!("malachite landings by support and clue: {counts:?}");
    counts
}

/// Without strata the red canyon columns expose the same eligible limestone as a cliff.
#[test]
fn nugget_landing_on_bare_red_rock_without_strata() {
    let (rules, mut config) = dense_malachite();
    config.blocks.strata.clear();
    let counts = malachite_landings(config, &rules.blocks.0);
    let nugget = "ground_malachite_nugget";
    assert_eq!(counts.get(&("veloren_grass", nugget)), Some(&1371));
    assert_eq!(counts.get(&("limestone_raw", nugget)), Some(&949));
}

/// A thin terracotta band keeps the same ore in range but permits only pebbles.
#[test]
fn nugget_landing_keeps_terracotta_for_pebbles_only() {
    let (rules, mut config) = dense_malachite();
    // The full 48-block stack would bury every host below the 16-block clue range.
    config.blocks.strata.truncate(1);
    let counts = malachite_landings(config, &rules.blocks.0);
    assert_eq!(
        counts.get(&("red_terracotta", "loose_limestone")),
        Some(&949)
    );
    assert!(
        !counts.contains_key(&("red_terracotta", "ground_malachite_nugget"))
    );
}

/// An ore assigned directly to the grass role must reject both kinds of surface clue.
#[test]
fn nugget_landing_rejects_ore_bound_as_grass() {
    let (rules, mut config) = dense_malachite();
    config.blocks.strata.clear();
    // A pack can also bind a mineral omitted from its veins, or either old unhosted ore.
    for ore in ["ore_malachite", "ore_diamond", "coal_ore", "iron_ore"] {
        config.blocks.grass = format!("horizon:{ore}").parse().unwrap();
        let counts = malachite_landings(config.clone(), &rules.blocks.0);
        assert_eq!(counts.get(&(ore, "air")), Some(&1371), "{ore}");
        assert!(!counts.contains_key(&(ore, "ground_malachite_nugget")));
    }
}

/// Force clues under actual trees and in submerged columns, comparing against
/// a treeless control and an unmarked forest with all its original decorations.
#[test]
fn final_occupancy_preserves_wood_foliage_and_water() {
    // Share the forced rolls with the support tests but preserve the forest's caves and flora.
    let (rules, mut config) = dense_malachite();
    let blocks = rules.blocks.0.as_ref();
    let mut original = config.clone();
    original.ores.clear();
    original.geology = None;
    let forest = TerrainGenerator::new(original, blocks).unwrap();
    let marked = TerrainGenerator::new(config.clone(), blocks).unwrap();
    config.tree_chance = 0.;
    let open = TerrainGenerator::new(config, blocks).unwrap();
    let nugget = blocks.state_by_name("ground_malachite_nugget").unwrap();
    let loose = blocks.state_by_name("loose_limestone").unwrap();
    let (mut logs, mut leaves, mut overlays, mut replaced) = (0, 0, 0, 0);
    let mut chunks = std::collections::BTreeMap::new();
    for (x, z) in [
        (1888, -1362),
        (1962, -1383),
        (-2360, -5166),
        (3736, -2828),
        (3712, -2552),
        (96, -512),
    ] {
        let origin = ChunkPos::from_world(IVec3::new(x, 0, z)).0.origin();
        for z in origin.z..origin.z + 32 {
            for x in origin.x..origin.x + 32 {
                let surface = forest.surface_at(x, z);
                let (pos, local) =
                    ChunkPos::from_world(IVec3::new(x, surface.ground + 1, z));
                let [before, treeless, after] =
                    chunks.entry(pos).or_insert_with(|| {
                        let chunks =
                            [&forest, &open, &marked].map(|g| g.generate(pos));
                        assert_eq!(chunks[0].visuals(), chunks[2].visuals());
                        overlays += chunks[0]
                            .visuals()
                            .into_iter()
                            .flat_map(|v| v.entries())
                            .count();
                        chunks
                    });
                let original = before.get(local);
                let actual = after.get(local);
                if surface.water.is_some() {
                    assert_eq!(actual, original);
                    continue;
                }
                if ![loose, nugget].contains(&treeless.get(local)) {
                    continue;
                }
                let name = blocks.block_of(original).name.path();
                if name.ends_with("_log") || name.ends_with("_leaves") {
                    logs += usize::from(name.ends_with("_log"));
                    leaves += usize::from(name.ends_with("_leaves"));
                    assert_eq!(actual, original, "tree at {x}, {z}");
                } else if blocks.property(original, "source_sprite").is_some() {
                    assert!(actual == original || actual == nugget);
                    replaced += usize::from(actual == nugget);
                }
            }
        }
    }
    println!(
        "protected logs={logs}, leaves={leaves}, overlays={overlays}, plants yielding to nuggets={replaced}"
    );
    assert!(logs > 0 && leaves > 0 && overlays > 0 && replaced > 0);
}
