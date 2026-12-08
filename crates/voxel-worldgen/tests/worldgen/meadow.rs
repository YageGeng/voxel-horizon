//! Grassland cover across generated surfaces and chunk boundaries.
use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_worldgen::{Biome, TerrainGenerator};

use super::common::{REFERENCE_SEED, World, name_of, registry, settings};

/// Every block the habitat rules can place on grass.
const GROUND_COVER: [&str; 7] = [
    "short_grass",
    "tall_grass",
    "seed_grass",
    "poppy",
    "fern",
    "fallen_branch",
    "reed",
];

/// A flat grass surface ends at a vertical chunk boundary under a seeded mosaic of plants and clearings.
#[test]
fn meadow_patches_survive_reversed_generation_across_chunk_faces() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    config.height_spline = vec![[-1., 31.], [1., 31.]];
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.sea_level = None;
    config.tree_chance = 0.;
    config.loose = None;
    let g = TerrainGenerator::new(config.clone(), &r).unwrap();
    let reverse = TerrainGenerator::new(config.clone(), &r).unwrap();
    config.seed = 19;
    let other = TerrainGenerator::new(config, &r).unwrap();
    let mut differs = false;
    let mut flowers = 0;
    let mut grass = 0;
    let mut densities = [0_u8; 64];
    let mut chunks = Vec::new();
    for cx in -1..1 {
        for cz in -1..1 {
            let base = ChunkPos(IVec3::new(cx, 0, cz));
            let above = ChunkPos(base.0 + IVec3::Y);
            let ground = g.generate(base);
            let plants = g.generate(above);
            differs |= plants != other.generate(above);
            for x in 0..32 {
                for z in 0..32 {
                    let p = IVec3::new(cx * 32 + x, 32, cz * 32 + z);
                    let id = plants.get(ChunkPos::from_world(p).1);
                    assert_eq!(
                        name_of(
                            &r,
                            ground.get(ChunkPos::from_world(p - IVec3::Y).1)
                        ),
                        "grass"
                    );
                    match name_of(&r, id) {
                        "air" => continue,
                        "short_grass" | "tall_grass" | "seed_grass" => {
                            grass += 1
                        }
                        "poppy" => flowers += 1,
                        other => panic!("unexpected {other} at {p}"),
                    }
                    let patch = (p.x + 32) / 8 + 8 * ((p.z + 32) / 8);
                    densities[usize::try_from(patch).unwrap()] += 1;
                }
            }
            chunks.extend([(base, ground), (above, plants)]);
        }
    }
    assert!(
        grass > flowers && flowers > 0,
        "expected both plants, got {grass} grass and {flowers} flowers"
    );
    assert!(
        densities.contains(&0) && densities.iter().any(|n| *n >= 6),
        "expected clearings and patches: {densities:?}"
    );
    assert!(
        differs,
        "changing only the seed must change plant locations on a flat plain"
    );
    for (pos, expected) in chunks.into_iter().rev() {
        assert_eq!(reverse.generate(pos), expected, "{pos:?}");
    }
}

/// A shoreline transect keeps its underlying trees, dry ground and underwater sediment; plants
/// and loose stones only fill air.
#[test]
fn meadow_only_replaces_air_above_dry_grass() {
    let r = registry();
    let decorated =
        TerrainGenerator::new(settings(REFERENCE_SEED), &r).unwrap();
    let mut bare = settings(REFERENCE_SEED);
    bare.habitats = None;
    bare.loose = None;
    let bare = TerrainGenerator::new(bare, &r).unwrap();
    let mut world = World::from(&bare);
    let mut plants = 0;
    let mut features = std::collections::BTreeSet::new();
    for cx in -36..=-35 {
        let pos = ChunkPos(IVec3::new(cx, 1, -10));
        let actual = decorated.generate(pos);
        let original = bare.generate(pos);
        for local in
            (0..Chunk::VOLUME).filter_map(voxel_chunk::LocalPos::from_index)
        {
            let p = pos.origin() + local.as_ivec3();
            let old = original.get(local);
            features.insert(name_of(&r, old));
            assert!(!GROUND_COVER.contains(&name_of(&r, old)));
            if GROUND_COVER.contains(&name_of(&r, actual.get(local))) {
                plants += 1;
                assert_eq!(old, BlockId::AIR, "{p}");
                assert_eq!(
                    name_of(&r, world.block(p - IVec3::Y)),
                    "grass",
                    "{p}"
                );
                assert_eq!(bare.surface_height(p.x, p.z), p.y - 1);
            } else if matches!(name_of(&r, actual.get(local)), "rock" | "flint")
            {
                // Loose stones likewise fill only air, on dry grass, sand or snow.
                assert_eq!(old, BlockId::AIR, "{p}");
                assert!(
                    ["grass", "snowy_grass", "sand", "snow"]
                        .contains(&name_of(&r, world.block(p - IVec3::Y))),
                    "{p}"
                );
            } else {
                assert_eq!(actual.get(local), old, "{p}");
            }
        }
    }
    assert!(plants > 0);
    for required in ["sand", "water", "grass", "log", "leaves"] {
        assert!(
            features.contains(required),
            "missing {required} in {features:?}"
        );
    }
}

/// Exposed caves remove support even when the plant and its surface belong to different chunks.
#[test]
fn plants_do_not_float_above_carved_surfaces() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.sea_level = None;
    config.tree_chance = 0.;
    config.cave_min_depth = -1;
    config.cave_threshold = 2.;
    for height in [30., 31.] {
        config.height_spline = vec![[-1., height], [1., height]];
        let g = TerrainGenerator::new(config.clone(), &r).unwrap();
        for y in 0..=1 {
            let chunk = g.generate(ChunkPos(IVec3::new(0, y, 0)));
            assert_eq!(
                chunk,
                Chunk::Uniform(BlockId::AIR),
                "height {height}, chunk y {y}"
            );
        }
    }
}

/// On the same flat terrain, temperate grass is covered while cold or arid biomes stay bare.
#[test]
fn meadow_tracks_the_grassland_climate() {
    let r = registry();
    let mut config = settings(5);
    config.height_spline = vec![[-1., 31.], [1., 31.]];
    config.detail_frequency = 0.;
    config.sea_level = None;
    config.tree_chance = 0.;
    config.loose = None;
    let g = TerrainGenerator::new(config, &r).unwrap();
    let mut world = World::from(&g);
    let mut plants = [0_u64; 2];
    for x in -256..256 {
        for z in -64..64 {
            let id = world.block(IVec3::new(x, 32, z));
            let biome = g.biome(x, z);
            match biome {
                Biome::Plains | Biome::Forest => {
                    let i = usize::from(biome == Biome::Forest);
                    plants[i] += u64::from(id != BlockId::AIR);
                }
                Biome::Desert | Biome::Snowy => assert_eq!(id, BlockId::AIR),
            }
        }
    }
    assert!(plants.iter().all(|&count| count > 0), "{plants:?}");
}
