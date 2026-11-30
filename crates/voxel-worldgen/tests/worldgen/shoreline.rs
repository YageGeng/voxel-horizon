use glam::IVec3;
use voxel_block::{BlockId, FromJson};
use voxel_chunk::{ChunkPos, LocalPos};
use voxel_worldgen::{Biome, TerrainGenerator, WorldgenConfig};

use super::common::{
    CONFIG, NAMES, World, block_at, generator_with_seed, name_of, registry,
    registry_from_names,
};

/// Packs without a gravel mapping retain the original wet and dry surfaces.
#[test]
fn shoreline_surface_follows_water_cover() {
    let names: Vec<_> =
        NAMES.iter().copied().filter(|&n| n != "gravel").collect();
    let registry = registry_from_names(&names);
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.gravel = None;
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    let level = config.sea_level.unwrap();
    for height in [level - 1, level] {
        config.height_spline = vec![[-1., height as f32], [1., height as f32]];
        let g = TerrainGenerator::new(config.clone(), &registry).unwrap();
        for (biome, bed, shore) in [
            (Biome::Plains, "dirt", "grass"),
            (Biome::Snowy, "dirt", "snowy_grass"),
            (Biome::Desert, "sand", "sand"),
        ] {
            let (x, z) = (-4096..4096)
                .step_by(64)
                .flat_map(|x| (-4096..4096).step_by(64).map(move |z| (x, z)))
                .find(|&(x, z)| g.biome(x, z) == biome)
                .expect("a column in each biome");
            assert_eq!(
                name_of(&registry, block_at(&g, IVec3::new(x, height, z))),
                if height < level { bed } else { shore },
                "{biome:?} at {height}"
            );
        }
    }
}

/// Water meets the bed and sky at the same heights across chunk boundaries.
#[test]
fn still_water_crosses_chunk_borders_and_leaves_caves_dry() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.height_spline = vec![[-1., -2.], [1., -2.]];
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.tree_chance = 0.;
    // Every cell deep enough to carve is a cave for this fixture.
    config.cave_threshold = 2.;

    let forward = TerrainGenerator::new(config.clone(), &registry).unwrap();
    let backward = TerrainGenerator::new(config, &registry).unwrap();
    let chunks: Vec<_> = [-1, 0]
        .into_iter()
        .flat_map(|x| (-1..=1).map(move |y| ChunkPos(IVec3::new(x, y, 0))))
        .map(|pos| (pos, forward.generate(pos)))
        .collect();
    for (pos, chunk) in chunks.iter().rev() {
        assert_eq!(*chunk, backward.generate(*pos));
        let x = if pos.0.x < 0 { -1 } else { 0 };
        for (y, expected) in [
            (-7, "air"),
            (-2, "gravel"),
            (-1, "water"),
            (0, "water"),
            (31, "water"),
            (32, "water"),
            (48, "water"),
            (49, "air"),
        ] {
            let (owner, local) = ChunkPos::from_world(IVec3::new(x, y, 0));
            if owner == *pos {
                assert_eq!(
                    name_of(&registry, chunk.get(local)),
                    expected,
                    "({x}, {y}, 0)"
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
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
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
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.biome_frequency = 0.;
    config.tree_chance = 1.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    // This grassy root at the waterline overhangs a submerged eastern neighbor.
    let root = IVec3::new(-80, 48, -46);
    let beach = IVec3::new(-5, 49, -26);
    let mut world = World::from(&generator);
    for (cell, expected) in [
        (root, "grass"),
        (root + IVec3::Y, "log"),
        (root + IVec3::X, "water"),
        (root + IVec3::X + 5 * IVec3::Y, "leaves"),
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
    config.height_spline = vec![[-1., -6.], [1., -6.]];
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.ores.first_mut().unwrap().chance = 1.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let (pos, local) = ChunkPos::from_world(IVec3::new(0, -3, 0));
    let chunk = generator.generate(pos);
    assert_eq!(name_of(&registry, chunk.get(local)), "stone");
    assert_eq!(
        chunk.get(ChunkPos::from_world(IVec3::new(0, -2, 0)).1),
        BlockId::AIR
    );
}

/// A pack can reuse sand for grass without growing trees on its beach deposits.
#[test]
fn tree_roots_follow_ground_cover_even_when_block_ids_match() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.grass = config.blocks.sand.clone();
    config.biome_frequency = 0.;
    config.tree_chance = 1.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let mut world = World::from(&generator);
    for (ground, supports_tree) in [
        (IVec3::new(-6, 48, -29), true),
        (IVec3::new(-5, 49, -26), false),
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
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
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
    config.height_spline = vec![[-1., 12.], [1., 12.]];
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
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
    let (g, r) = generator_with_seed(20261128);
    let mut world = World::from(&g);
    let level = g.config().sea_level.unwrap();
    // This transect crosses the beach in the shoreline camera, then a gravel seam at x=32.
    for (x, y, z, top, soil) in [
        (-6, 48, -29, "grass", "dirt"),
        (-5, 49, -26, "sand", "sand"),
        (-2, 48, -26, "sand", "sand"),
        (-1, 47, -26, "sand", "sand"),
        (7, 42, -26, "dirt", "dirt"),
        (31, 38, -26, "gravel", "gravel"),
        (32, 38, -26, "gravel", "gravel"),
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
            y < level,
            "{ground}"
        );
    }
}

/// Disabling the sea before creating a world must use the dry configuration.
#[test]
fn generator_uses_the_current_sea_configuration() {
    let r = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    let wet = TerrainGenerator::new(config.clone(), &r).unwrap();
    let shore = IVec3::new(32, 48, -26);
    assert_eq!(name_of(&r, block_at(&wet, shore)), "water");
    config.sea_level = None;
    let g = TerrainGenerator::new(config, &r).unwrap();
    assert_eq!(block_at(&g, shore), BlockId::AIR);
}
