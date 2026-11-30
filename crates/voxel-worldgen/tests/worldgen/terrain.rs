use glam::IVec3;
use voxel_block::{BlockId, FromJson};
use voxel_chunk::ChunkPos;
use voxel_worldgen::{Biome, TerrainGenerator, WorldgenConfig, WorldgenError};

use super::common::{
    CONFIG, World, block_at, generator_with_seed, name_of, registry,
};

/// Regenerating a chunk with a fixed seed reproduces all its cells.
#[test]
fn same_seed_same_chunk() {
    let (g, _) = generator_with_seed(1);
    let p = ChunkPos(IVec3::new(0, 1, 0));
    assert_eq!(g.generate(p), g.generate(p));
}

/// Changing only the seed changes the terrain along this transect.
#[test]
fn different_seed_differs() {
    let (a, _) = generator_with_seed(1);
    let (b, _) = generator_with_seed(2);
    let differs = (0..64).any(|i| {
        a.surface_height(i * 7, i * 3) != b.surface_height(i * 7, i * 3)
    });
    assert!(differs);
}

/// The surface height separates soil and rock from the water or air above.
#[test]
fn column_layers_follow_surface() {
    let (g, r) = generator_with_seed(7);
    let config = g.config();
    for (x, z) in [(10, 10), (-200, 37), (513, -1024)] {
        let h = g.surface_height(x, z);
        let top = name_of(&r, block_at(&g, IVec3::new(x, h, z)));
        let above = block_at(&g, IVec3::new(x, h + 1, z));
        let expected = if config.sea_level.is_some_and(|level| h < level) {
            assert!(matches!(top, "dirt" | "sand" | "gravel"), "{top}");
            "water"
        } else {
            assert!(
                matches!(top, "grass" | "sand" | "snowy_grass" | "snow"),
                "{top}"
            );
            "air"
        };
        assert_eq!(name_of(&r, above), expected);
        let deep = IVec3::new(x, h - config.dirt_depth - 1, z);
        assert_eq!(name_of(&r, block_at(&g, deep)), "stone");
    }
}

/// Ground above the configured snow line has snow cover.
#[test]
fn snow_line_forces_snow() {
    let (g, r) = generator_with_seed(7);
    let (x, z) = (-4000..4000)
        .step_by(16)
        .flat_map(|x| (-4000..4000).step_by(16).map(move |z| (x, z)))
        .find(|(x, z)| g.surface_height(*x, *z) >= 140)
        .expect("seed 7 has mountains above the snow line");
    let h = g.surface_height(x, z);
    assert_eq!(name_of(&r, block_at(&g, IVec3::new(x, h, z))), "snow");
}

/// Terrain heights leave room for bedrock-depth caves and tree crowns.
#[test]
fn heights_stay_inside_world() {
    let (g, _) = generator_with_seed(3);
    for i in -50..50 {
        let h = g.surface_height(i * 97, i * -61);
        assert!((-120..250).contains(&h), "{h}");
    }
}

/// Chunk above terrain is uniform air.
#[test]
fn chunk_above_terrain_is_uniform_air() {
    let (g, _) = generator_with_seed(1);
    assert_eq!(
        g.generate(ChunkPos(IVec3::new(0, 7, 0))).uniform(),
        Some(BlockId::AIR)
    );
    assert_eq!(
        g.generate(ChunkPos(IVec3::new(0, 9, 0))).uniform(),
        Some(BlockId::AIR)
    );
}

/// The outermost columns at both ends of each axis can host a tree.
#[test]
fn trees_grow_at_horizontal_world_edges() {
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.height_spline = vec![[-1., 12.], [1., 12.]];
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.cave_min_depth = 32;
    config.sea_level = None;
    config.tree_chance = 1.;
    let registry = registry();
    let log = registry.default_state(registry.block_by_name("log").unwrap());
    let g = TerrainGenerator::new(config, &registry).unwrap();
    for (x, z) in [(i32::MAX, i32::MIN), (i32::MIN, i32::MAX)] {
        assert_eq!(block_at(&g, IVec3::new(x, 13, z)), log);
    }
}

/// A maximum protection depth prevents carving below sea level in every profile.
#[test]
fn maximum_cave_depth_protects_negative_elevations() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.height_spline = vec![[-1., -20.], [1., -20.]];
    config.detail_frequency = 0.;
    config.cave_min_depth = i32::MAX;
    config.cave_threshold = 2.;
    config.ores.clear();

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    assert_eq!(
        name_of(&registry, block_at(&generator, IVec3::new(0, -30, 0))),
        "stone"
    );
}

/// Missing terrain roles identify the field and requested block.
#[test]
fn unknown_block_name_reports_field() {
    let mut config: WorldgenConfig = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.sand = "sandd".parse().unwrap();
    let err = TerrainGenerator::new(config, &registry())
        .err()
        .expect("invalid block");
    assert_eq!(
        err,
        WorldgenError::UnknownBlock {
            field: "sand".to_owned(),
            name: "sandd".parse().unwrap()
        }
    );
}

/// Unknown blocks are reported with their full id.
#[test]
fn unknown_block_reports_full_id() {
    let mut config: WorldgenConfig = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.stone = "granite".parse().unwrap();
    let err = TerrainGenerator::new(config, &registry())
        .err()
        .expect("invalid block");
    assert!(err.to_string().contains("`horizon:granite`"), "{err}");
}

/// Caves never breach top layers.
#[test]
fn caves_never_breach_top_layers() {
    let (g, _) = generator_with_seed(11);
    let mut w = World::from(&g);
    for x in (-64..64).step_by(5) {
        for z in (-64..64).step_by(5) {
            let h = g.surface_height(x, z);
            for y in h - 3..=h {
                assert_ne!(
                    w.block(IVec3::new(x, y, z)),
                    BlockId::AIR,
                    "({x},{y},{z}) h={h}"
                );
            }
        }
    }
}

/// Caves exist underground.
#[test]
fn caves_exist_underground() {
    let (g, _) = generator_with_seed(11);
    let air = (-3..0)
        .flat_map(|y| (-2..2).map(move |x| ChunkPos(IVec3::new(x, y, 0))))
        .map(|p| g.generate(p))
        .any(|c| {
            c.uniform().is_none() && {
                let mut found = false;
                for i in 0..32u32 {
                    let p = voxel_chunk::LocalPos::new(i, i, 31 - i).unwrap();
                    found |= c.get(p) == BlockId::AIR;
                }
                found
            }
        });
    assert!(air);
}

/// A tree rooted on the east edge contributes leaves to the neighboring chunk.
#[test]
fn trees_match_across_chunk_border() {
    let (g, r) = generator_with_seed(5);
    let mut world = World::from(&g);
    // The bundled seed places a five-block trunk on the last column of this chunk.
    let root = IVec3::new(-65505, 57, -58);
    let top = root + IVec3::Y * 5;
    assert_eq!(name_of(&r, world.block(root + IVec3::Y)), "log");
    assert_eq!(name_of(&r, world.block(top)), "log");
    assert_eq!(
        name_of(&r, world.block(top + IVec3::new(1, 1, 0))),
        "leaves"
    );
}

/// Trees grow only on plains grass.
#[test]
fn trees_grow_only_on_plains_grass() {
    let (g, r) = generator_with_seed(5);
    let mut world = World::from(&g);
    let mut seen = 0;
    for x in -256..256 {
        for z in -64..64 {
            let ground = IVec3::new(x, g.surface_height(x, z), z);
            if name_of(&r, world.block(ground + IVec3::Y)) == "log" {
                seen += 1;
                assert_eq!(g.biome(x, z), Biome::Plains);
                assert_eq!(name_of(&r, world.block(ground)), "grass");
            }
        }
    }
    assert!(seen > 0);
}

/// Generation remains deterministic with features.
#[test]
fn generation_remains_deterministic_with_features() {
    let (g, _) = generator_with_seed(5);
    for x in -3..3 {
        let p = ChunkPos(IVec3::new(x, 1, 0));
        assert_eq!(g.generate(p), g.generate(p));
    }
}

/// Unsafe settings fail during construction before workers sample a distant column.
#[test]
fn generator_rejects_unsafe_continent_frequency() {
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.continent_frequency = 1.0;
    assert!(matches!(
        TerrainGenerator::new(config, &registry()),
        Err(WorldgenError::InvalidFrequency {
            field: "continent_frequency",
            ..
        })
    ));
}
