use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_worldgen::{Biome, TerrainGenerator, WorldgenError};

use super::common::{
    REFERENCE_SEED, World, block_at, generator_with_seed, name_of, registry,
    settings,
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
    let r = registry();
    let mut config = settings(7);
    // Check the soil profile before any surface decoration can occupy the dry cell.
    config.habitats = None;
    config.loose = None;
    let g = TerrainGenerator::new(config, &r).unwrap();
    let config = g.config();
    for (x, z, top, above) in [
        (10, 10, "grass", "air"),
        (-200, 37, "snowy_grass", "air"),
        (513, -1024, "snowy_grass", "air"),
    ] {
        let h = g.surface_height(x, z);
        assert_eq!(name_of(&r, block_at(&g, IVec3::new(x, h, z))), top);
        assert_eq!(name_of(&r, block_at(&g, IVec3::new(x, h + 1, z))), above);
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
    let mut config = settings(REFERENCE_SEED);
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
    let mut config = settings(REFERENCE_SEED);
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
    let mut config = settings(REFERENCE_SEED);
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
    let mut config = settings(REFERENCE_SEED);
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

/// Both grassland biomes grow trees and the forest has distinctly denser cover. About one
/// forest tree in five is a birch with the vanilla longer trunk; plains grow none.
#[test]
fn forest_has_denser_cover_and_mixes_in_birches() {
    let (g, r) = generator_with_seed(5);
    let mut world = World::from(&g);
    let mut grass = [0_u32; 2];
    let mut roots = [0_u32; 2];
    let mut birches = [0_u32; 2];
    for x in -256..256 {
        for z in -64..64 {
            let p = IVec3::new(x, g.surface_height(x, z), z);
            let trunk = name_of(&r, world.block(p + IVec3::Y));
            let tree = matches!(trunk, "log" | "birch_log");
            let eligible = name_of(&r, world.block(p)) == "grass";
            if tree {
                assert!(
                    eligible
                        && matches!(
                            g.biome(x, z),
                            Biome::Plains | Biome::Forest
                        )
                );
                let length = (1..)
                    .take_while(|&dy| {
                        name_of(&r, world.block(p + IVec3::Y * dy)) == trunk
                    })
                    .count();
                let lengths = if trunk == "birch_log" { 5..=7 } else { 4..=6 };
                assert!(
                    lengths.contains(&length),
                    "{trunk} of {length} at {p}"
                );
            }
            if eligible {
                let slot = usize::from(g.biome(x, z) == Biome::Forest);
                grass[slot] += 1;
                roots[slot] += u32::from(tree);
                birches[slot] += u32::from(trunk == "birch_log");
            }
        }
    }
    assert!(roots[0] > 0 && roots[1] > 0);
    assert!(
        u64::from(roots[1]) * u64::from(grass[0])
            > 2 * u64::from(roots[0]) * u64::from(grass[1])
    );
    let share = f64::from(birches[1]) / f64::from(roots[1]);
    assert!(
        birches[0] == 0 && (0.1..0.3).contains(&share),
        "birches {birches:?} among roots {roots:?}"
    );
}

/// A birch crown crossing into the next chunk keeps its leaves there, and a fresh generator
/// produces the same chunks around it in reverse order.
#[test]
fn birch_crowns_cross_chunk_borders_in_any_order() {
    let (g, r) = generator_with_seed(5);
    let mut world = World::from(&g);
    // The last column of a chunk, whose crown reaches two columns into the next one.
    let root = (-256..256)
        .step_by(32)
        .flat_map(|x0| (-64..64).map(move |z| (x0 + 31, z)))
        .map(|(x, z)| IVec3::new(x, g.surface_height(x, z), z))
        .find(|&p| name_of(&r, world.block(p + IVec3::Y)) == "birch_log")
        .expect("a birch rooted on the last column of a chunk");
    let trunk = (1..)
        .take_while(|&dy| {
            name_of(&r, world.block(root + IVec3::Y * dy)) == "birch_log"
        })
        .count() as i32;
    // The cell east of the trunk one layer above its top is never trimmed.
    let east = root + IVec3::new(1, trunk + 1, 0);
    assert_ne!(ChunkPos::from_world(east).0, ChunkPos::from_world(root).0);
    assert_eq!(name_of(&r, world.block(east)), "birch_leaves");

    let mut chunks: Vec<_> = [-2, 2]
        .into_iter()
        .flat_map(|dx| [-2, 2].map(|dz| (dx, dz)))
        .flat_map(|(dx, dz)| [1, trunk + 2].map(|dy| IVec3::new(dx, dy, dz)))
        .map(|offset| ChunkPos::from_world(root + offset).0)
        .collect();
    chunks.sort_by_key(|pos| pos.0.to_array());
    chunks.dedup();
    let forward: Vec<_> = chunks.iter().map(|&pos| g.generate(pos)).collect();
    let (fresh, _) = generator_with_seed(5);
    for (&pos, expected) in chunks.iter().zip(&forward).rev() {
        assert_eq!(fresh.generate(pos), *expected, "{pos:?}");
    }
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
    let mut config = settings(REFERENCE_SEED);
    config.continent_frequency = 1.0;
    assert!(matches!(
        TerrainGenerator::new(config, &registry()),
        Err(WorldgenError::InvalidFrequency {
            field: "continent_frequency",
            ..
        })
    ));
}
