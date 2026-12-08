use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{ChunkPos, LocalPos};
use voxel_worldgen::{Biome, TerrainGenerator, WaterBody, WorldgenConfig};

use super::common::{
    CONFIG, NAMES, REFERENCE_SEED, World, block_at, generator_with_seed,
    name_of, registry, registry_from_names, settings,
};

/// At the world floor this rim cannot hold even one block of lake water.
#[test]
fn a_lake_cannot_rise_above_a_bank_at_the_world_floor() {
    let mut config = settings(166);
    config.sea_level = Some(-128);
    // Isolate the height and water profile so approved vegetation cannot occupy the expected air.
    config.habitats = None;
    config.tree_chance = 0.;
    let registry = registry();
    let g = TerrainGenerator::new(config, &registry).unwrap();
    let mut world = World::from(&g);
    for z in [291, 292] {
        assert_eq!(g.surface_height(-722, z), -128);
        assert_eq!(g.water_column(-722, z), None);
        for y in -127..=-120 {
            assert_eq!(world.block(IVec3::new(-722, y, z)), BlockId::AIR);
        }
    }
}

/// A cold ocean point query resolves the same water as a generated chunk without planning a watershed.
#[test]
fn ocean_point_queries_skip_watershed_construction() {
    let (g, registry) = generator_with_seed(166);
    let (kind, water) = g.water_column(0, 0).expect("ocean at spawn");
    assert_eq!((kind, *water.end()), (WaterBody::Ocean, 48));
    assert_eq!(g.surface_height(0, 0), water.start() - 1);
    assert_eq!(g.watershed_cache_stats().builds, 0);

    let mut world = World::from(&g);
    for y in water.clone() {
        assert_eq!(
            name_of(&registry, world.block(IVec3::new(0, y, 0))),
            "water"
        );
    }
    assert_eq!(g.water_column(0, 0), Some((kind, water)));
}

/// The ocean bed and its immediately adjacent dry bank meet even at the playable height limits.
#[test]
fn ocean_coast_respects_extreme_playable_sea_levels() {
    let registry = registry();
    for level in [255, -121] {
        let mut config = settings(REFERENCE_SEED);
        config.sea_level = Some(level);
        let g = TerrainGenerator::new(config, &registry).unwrap();
        let mut world = World::from(&g);
        for (x, z) in [(-1134, -306), (-968, -1360)] {
            let (kind, water) = g.water_column(x, z).expect("ocean column");
            assert_eq!((kind, *water.end()), (WaterBody::Ocean, level));
            let bed = g.surface_height(x, z);
            assert_eq!(*water.start(), bed + 1);
            assert!((-128..level).contains(&bed), "bed {bed} at {x},{z}");
            if (x, z) == (-1134, -306) {
                assert_eq!(
                    bed,
                    level - 1,
                    "the first submerged column is one block deep"
                );
            }
            let bed_block =
                name_of(&registry, world.block(IVec3::new(x, bed, z)));
            assert!(!matches!(bed_block, "air" | "water"));
            for y in water {
                assert_eq!(
                    name_of(&registry, world.block(IVec3::new(x, y, z))),
                    "water",
                    "{x},{y},{z}"
                );
            }
            assert_eq!(world.block(IVec3::new(x, level + 1, z)), BlockId::AIR);
        }
        let (x, z) = (-1133, -306);
        assert_eq!(g.water_at(x, z), None);
        assert!(
            g.surface_height(x, z) >= level,
            "dry bank below sea level {level}"
        );
        assert!(!matches!(
            name_of(&registry, world.block(IVec3::new(x, level, z))),
            "air" | "water"
        ));
    }
}

/// Packs without a gravel mapping retain the original wet and dry surfaces.
#[test]
fn shoreline_surface_follows_water_cover() {
    let names: Vec<_> =
        NAMES.iter().copied().filter(|&n| n != "gravel").collect();
    let registry = registry_from_names(&names);
    let mut config = settings(REFERENCE_SEED);
    config.blocks.gravel = None;
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.habitats = None;
    config.loose = None;
    let g = TerrainGenerator::new(config, &registry).unwrap();
    let mut w = World::from(&g);
    // Every column lies at least 32 blocks inside its biome, clear of the band where edge
    // noise interleaves biomes, so retuning that noise keeps these samples valid.
    for (biome, wet, dry, bed, top) in [
        (Biome::Plains, (-1440, -584), (0, 0), "dirt", "grass"),
        (Biome::Forest, (-1156, -342), (-166, -174), "dirt", "grass"),
        (
            Biome::Snowy,
            (-1234, -196),
            (-22, -152),
            "dirt",
            "snowy_grass",
        ),
        (Biome::Desert, (-422, 1326), (-654, 930), "sand", "sand"),
    ] {
        for ((x, z), cover, above) in [(wet, bed, "water"), (dry, top, "air")] {
            assert_eq!(g.biome(x, z), biome);
            let p = IVec3::new(x, g.surface_height(x, z), z);
            assert_eq!(name_of(&registry, w.block(p)), cover);
            assert_eq!(name_of(&registry, w.block(p + IVec3::Y)), above);
        }
    }
}

/// Water meets the bed and sky at the same heights across chunk boundaries.
#[test]
fn still_water_crosses_chunk_borders_and_leaves_caves_dry() {
    let registry = registry();
    let mut config = settings(REFERENCE_SEED);
    config.height_spline = vec![[-1., -2.], [1., -2.]];
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.tree_chance = 0.;
    // Every cell deep enough to carve is a cave for this fixture.
    config.cave_threshold = 2.;

    let forward = TerrainGenerator::new(config.clone(), &registry).unwrap();
    let backward = TerrainGenerator::new(config, &registry).unwrap();
    // Two adjacent deep-sea columns share a bed at -8, with an entire water chunk above it.
    let border: i32 = -1440;
    let z: i32 = -336;
    let chunks: Vec<_> = [border - 1, border]
        .into_iter()
        .flat_map(|x| {
            (-1..=1).map(move |y| {
                ChunkPos(IVec3::new(x.div_euclid(32), y, z.div_euclid(32)))
            })
        })
        .map(|pos| (pos, forward.generate(pos)))
        .collect();
    for (pos, chunk) in chunks.iter().rev() {
        assert_eq!(*chunk, backward.generate(*pos));
        let x = if pos.0.x == border / 32 {
            border
        } else {
            border - 1
        };
        for (y, expected) in [
            (-13, "air"),
            (-7, "water"),
            (0, "water"),
            (31, "water"),
            (32, "water"),
            (48, "water"),
            (49, "air"),
        ] {
            let (owner, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            if owner == *pos {
                assert_eq!(
                    name_of(&registry, chunk.get(local)),
                    expected,
                    "({x},{y},{z})"
                );
            }
        }
        if pos.0.y == 0 {
            assert_eq!(
                chunk.uniform().map(|id| name_of(&registry, id)),
                Some("water")
            );
        }
    }
}

/// Inland plains at exactly sea level stay grassy even where the sediment noise favors sand.
#[test]
fn inland_flats_at_sea_level_keep_grass() {
    let registry = registry();
    let mut config = settings(REFERENCE_SEED);
    config.height_spline = vec![[-1., 48.], [1., 48.]];
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.tree_chance = 0.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let chunk = generator.generate(ChunkPos(IVec3::Y));
    for x in 0..32 {
        for z in 0..32 {
            let local = LocalPos::new(x, 16, z).unwrap();
            assert_eq!(name_of(&registry, chunk.get(local)), "grass");
        }
    }
}

/// Submerged plains cannot sprout trees, while shoreline trees overhang the sea.
#[test]
fn shoreline_trees_overhang_water_from_dry_ground() {
    let registry = registry();
    let mut config = settings(REFERENCE_SEED);
    config.biome_frequency = 0.;
    config.tree_chance = 1.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    // This grassy root at the waterline overhangs a submerged western neighbor.
    let root = IVec3::new(-1156, 48, -247);
    let beach = IVec3::new(-1133, 48, -306);
    let mut world = World::from(&generator);
    for (cell, expected) in [
        (root, "grass"),
        (root + IVec3::Y, "log"),
        (root - IVec3::X, "water"),
        (root - IVec3::X + 5 * IVec3::Y, "leaves"),
        (beach, "sand"),
    ] {
        assert_eq!(name_of(&registry, world.block(cell)), expected, "{cell}");
    }
    assert_ne!(name_of(&registry, world.block(beach + IVec3::Y)), "log");
}

/// A content pack may select a different water block and a negative sea level.
#[test]
fn configured_water_block_survives_ore_placement() {
    let registry = registry();
    let mut source: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
    source["sea_level"] = (-3).into();
    source["blocks"]["water"] = "horizon:stone".into();
    let mut config: WorldgenConfig = serde_json::from_value(source).unwrap();
    config.seed = REFERENCE_SEED;
    config.height_spline = vec![[-1., -6.], [1., -6.]];
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.ores.first_mut().unwrap().chance = 1.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let (pos, local) = ChunkPos::from_world(IVec3::new(-1440, -3, -336));
    let chunk = generator.generate(pos);
    assert_eq!(name_of(&registry, chunk.get(local)), "stone");
    assert_eq!(
        chunk.get(ChunkPos::from_world(IVec3::new(-1440, -2, -336)).1),
        BlockId::AIR
    );
}

/// A pack can reuse sand for grass without growing trees on its beach deposits.
#[test]
fn tree_roots_follow_ground_cover_even_when_block_ids_match() {
    let registry = registry();
    let mut config = settings(REFERENCE_SEED);
    config.blocks.grass = config.blocks.sand.clone();
    config.biome_frequency = 0.;
    config.tree_chance = 1.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let mut world = World::from(&generator);
    for (ground, supports_tree) in [
        (IVec3::new(-1130, 46, -306), true),
        (IVec3::new(-1133, 48, -306), false),
    ] {
        assert_eq!(name_of(&registry, block_at(&generator, ground)), "sand");
        assert_eq!(
            name_of(&registry, world.block(ground + IVec3::Y)) == "log",
            supports_tree,
            "{ground}"
        );
    }
}

/// A missing or unregistered block reports its configuration path at load time.
#[test]
fn enabled_sea_requires_a_registered_water_block() {
    let registry = registry();
    let mut config = settings(REFERENCE_SEED);
    config.blocks.water = None;
    let missing = TerrainGenerator::new(config.clone(), &registry)
        .err()
        .expect("invalid water mapping");
    assert!(missing.to_string().contains("blocks.water"), "{missing}");
    config.blocks.water = Some("lake:spring".parse().unwrap());
    let unknown = TerrainGenerator::new(config.clone(), &registry)
        .err()
        .expect("invalid water mapping");
    assert!(unknown.to_string().contains("lake:spring"), "{unknown}");
    assert!(unknown.to_string().contains("blocks.water"), "{unknown}");
}

/// Old settings and packs that disable their water mapping still produce dry lowlands.
#[test]
fn omitted_sea_level_keeps_lowlands_dry() {
    // The original pack predates the water block as well as the sea settings.
    let names: Vec<_> =
        NAMES.iter().copied().filter(|&n| n != "water").collect();
    let registry = registry_from_names(&names);
    let mut source: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
    source.as_object_mut().unwrap().remove("sea_level");
    source["blocks"].as_object_mut().unwrap().remove("water");
    let mut config: WorldgenConfig = serde_json::from_value(source).unwrap();
    config.seed = REFERENCE_SEED;
    config.height_spline = vec![[-1., 12.], [1., 12.]];
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.habitats = None;
    config.loose = None;
    for mapping in [None, Some("lake:unregistered".parse().unwrap())] {
        config.blocks.water = mapping;

        let generator =
            TerrainGenerator::new(config.clone(), &registry).unwrap();
        let chunk = generator.generate(ChunkPos(IVec3::ZERO));
        for (height, expected) in [(12, "grass"), (13, "air")] {
            let (_, local) = ChunkPos::from_world(IVec3::Y * height);
            assert_eq!(name_of(&registry, chunk.get(local)), expected);
        }
    }
}

/// Checks the actual block layers on both sides of the shipped seed's shoreline.
#[test]
fn coastal_deposits_span_the_waterline_and_chunk_edges() {
    let (g, r) = generator_with_seed(REFERENCE_SEED);
    let mut world = World::from(&g);
    let level = g.config().sea_level.unwrap();
    // The fixed east coast has sand on both sides of its waterline and a gravel seam at x=-1152.
    for (x, y, z, top, soil) in [
        (-1130, 46, -306, "grass", "dirt"),
        (-1133, 48, -306, "sand", "sand"),
        (-1134, 47, -306, "sand", "sand"),
        (-1146, 45, -306, "dirt", "dirt"),
        (-1153, 41, -336, "gravel", "gravel"),
        (-1152, 41, -336, "gravel", "gravel"),
    ] {
        let ground = IVec3::new(x, y, z);
        assert_eq!(name_of(&r, world.block(ground)), top, "{ground}");
        for depth in 1..=g.config().dirt_depth {
            assert_eq!(
                name_of(&r, world.block(ground - IVec3::Y * depth)),
                soil,
                "{ground} at depth {depth}"
            );
        }
        assert_eq!(
            name_of(&r, world.block(ground + IVec3::Y)) == "water",
            (x <= -1134) && y < level,
            "{ground}"
        );
    }
}

/// Disabling the sea before creating a world must use the dry configuration.
#[test]
fn generator_uses_the_current_sea_configuration() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    let wet = TerrainGenerator::new(config.clone(), &r).unwrap();
    let shore = IVec3::new(-1134, 48, -306);
    assert_eq!(name_of(&r, block_at(&wet, shore)), "water");
    config.sea_level = None;
    let g = TerrainGenerator::new(config, &r).unwrap();
    assert_ne!(name_of(&r, block_at(&g, shore)), "water");
    assert!(g.water_at(shore.x, shore.z).is_none());
}
