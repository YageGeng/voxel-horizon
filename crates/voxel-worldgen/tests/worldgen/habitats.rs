//! Seeded plant communities across forests, freshwater margins and open grassland.
use std::collections::{BTreeMap, HashSet};

use glam::IVec3;
use voxel_chunk::ChunkPos;
use voxel_worldgen::{TerrainGenerator, WaterBody};

use super::common::{
    CONFIG, REFERENCE_SEED, World, name_of, registry, settings,
};

/// A real route crosses open grass, shaded floor, river and beaches without decorating the water.
#[test]
fn real_freshwater_route_has_distinct_plant_communities() {
    let r = registry();
    let g = TerrainGenerator::new(settings(REFERENCE_SEED), &r).unwrap();
    let mut world = World::from(&g);
    // A pack predating branches must produce identical terrain everywhere else.
    let mut previous: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
    previous["habitats"]
        .as_object_mut()
        .unwrap()
        .remove("fallen_branch");
    let mut previous: voxel_worldgen::WorldgenConfig =
        serde_json::from_value(previous).unwrap();
    previous.seed = REFERENCE_SEED;
    let previous = TerrainGenerator::new(previous, &r).unwrap();
    let mut previous = World::from(&previous);
    let mut counts = BTreeMap::new();
    let mut reeds = HashSet::new();
    let mut open_banks = 0;
    for z in 2560..2624 {
        for x in 448..576 {
            let surface = g.surface_at(x, z);
            let floor = IVec3::new(x, surface.ground, z);
            let cell = floor + IVec3::Y;
            let block = name_of(&r, world.block(cell));
            assert_eq!(
                name_of(&r, previous.block(cell)),
                if block == "fallen_branch" {
                    "air"
                } else {
                    block
                },
                "{cell}"
            );
            let ground = name_of(&r, world.block(floor));
            let beside_freshwater = || {
                (-2_i32..=2).any(|dx| {
                    (-2_i32..=2).any(|dz| {
                        if dx * dx + dz * dz > 4 {
                            return false;
                        }
                        let n = g.surface_at(x + dx, z + dz);
                        let Some((WaterBody::River | WaterBody::Lake, y)) =
                            n.water
                        else {
                            return false;
                        };
                        y > n.ground && (surface.ground - y).abs() <= 1
                    })
                })
            };
            if block == "air" && ground == "grass" {
                open_banks += usize::from(beside_freshwater());
            }
            if !matches!(
                block,
                "short_grass"
                    | "tall_grass"
                    | "seed_grass"
                    | "poppy"
                    | "fern"
                    | "fallen_branch"
                    | "reed"
            ) {
                continue;
            }
            *counts.entry(block).or_insert(0) += 1;
            assert_eq!(ground, "grass", "{cell}");
            if block == "reed" {
                assert!(
                    beside_freshwater(),
                    "reed away from freshwater at {cell}"
                );
                reeds.insert((x, z));
            }
            if matches!(block, "fern" | "fallen_branch") {
                let leaves_above = (1..=12).any(|dy| {
                    matches!(
                        name_of(&r, world.block(cell + IVec3::Y * dy)),
                        "leaves" | "birch_leaves"
                    )
                });
                assert!(leaves_above, "{block} outside a crown at {cell}");
            }
        }
    }
    for name in [
        "short_grass",
        "tall_grass",
        "seed_grass",
        "poppy",
        "fern",
        "fallen_branch",
        "reed",
    ] {
        assert!(counts.contains_key(name), "missing {name}: {counts:?}");
    }
    assert!(counts["short_grass"] > counts["seed_grass"]);
    assert!(
        open_banks > reeds.len(),
        "reeds should leave frequent breaks along suitable banks"
    );
    assert!(
        reeds.iter().any(|&(x, z)| reeds.contains(&(x + 1, z))
            || reeds.contains(&(x, z + 1))),
        "no reed stand has adjacent stalks"
    );
}

/// Groups straddling horizontal and vertical boundaries remain whole at negative coordinates.
#[test]
fn flower_groups_are_complete_across_chunk_borders_in_any_order() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    config.height_spline = vec![[-1., 31.], [1., 31.]];
    config.sea_level = None;
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.tree_chance = 0.;
    let serial = TerrainGenerator::new(config.clone(), &r).unwrap();
    let parallel = TerrainGenerator::new(config, &r).unwrap();
    let positions: Vec<_> = (-3..1)
        .flat_map(|x| (-3..1).map(move |z| ChunkPos(IVec3::new(x, 1, z))))
        .collect();
    let chunks: Vec<_> =
        positions.iter().map(|&pos| serial.generate(pos)).collect();
    std::thread::scope(|scope| {
        let worker = &parallel;
        let reverse: Vec<_> = positions
            .iter()
            .rev()
            .map(|&pos| scope.spawn(move || worker.generate(pos)))
            .collect();
        for (job, expected) in reverse.into_iter().zip(chunks.iter().rev()) {
            assert_eq!(job.join().unwrap(), *expected);
        }
    });
    let mut flowers = BTreeMap::<_, Vec<_>>::new();
    let mut world = World::from(&serial);
    // Only complete 15x15 community cells count towards the size requirement.
    for x in -90_i32..30 {
        for z in -90_i32..30 {
            let p = IVec3::new(x, 32, z);
            if name_of(&r, world.block(p)) == "poppy" {
                flowers
                    .entry((x.div_euclid(15), z.div_euclid(15)))
                    .or_default()
                    .push(ChunkPos::from_world(p).0);
            }
        }
    }
    assert!(
        !flowers.is_empty() && flowers.len() < 64,
        "a clearing should separate flower groups"
    );
    assert!(flowers.values().all(|g| (3..=5).contains(&g.len())));
    assert!(
        flowers.values().any(|g| g.windows(2).any(|p| p[0] != p[1])),
        "expected a group crossing a chunk boundary"
    );
}

/// Neither an exposed marine coast nor the mountain roof of a buried river is a reed bank.
#[test]
fn reeds_do_not_follow_coasts_or_buried_rivers() {
    let r = registry();
    let g = TerrainGenerator::new(settings(REFERENCE_SEED), &r).unwrap();
    let mut world = World::from(&g);
    for (x, z, kind) in [
        (-1134, -306, WaterBody::Ocean),
        (164, 197, WaterBody::River),
    ] {
        let reference = g.surface_at(x, z);
        let (actual, level) = reference.water.unwrap();
        assert_eq!(actual, kind);
        assert_eq!(reference.ground > level, kind == WaterBody::River);
        for dx in -2..=2 {
            for dz in -2..=2 {
                let y = g.surface_height(x + dx, z + dz);
                assert_ne!(
                    name_of(&r, world.block(IVec3::new(x + dx, y + 1, z + dz))),
                    "reed"
                );
            }
        }
    }
}

/// Invalid opted-in roles fail when loading the pack even if no plants would be visible at spawn.
#[test]
fn unknown_habitat_role_reports_the_field() {
    let mut config = settings(REFERENCE_SEED);
    config.habitats.as_mut().unwrap().fern = "horizon:unknown".parse().unwrap();
    let err = TerrainGenerator::new(config, &registry())
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("habitats.fern") && err.contains("horizon:unknown"),
        "{err}"
    );
}
