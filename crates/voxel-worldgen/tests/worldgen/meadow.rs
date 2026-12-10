//! Grassland cover across generated surfaces and chunk boundaries.
use std::collections::{BTreeMap, BTreeSet};

use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_worldgen::{Biome, TerrainGenerator, WorldgenConfig};

use super::common::{REFERENCE_SEED, World, name_of, registry, settings};

/// The full set of species expected on dry grass beyond both crown shade and the banks.
const OPEN_MEADOW: [&str; 7] = [
    "short_grass",
    "tall_grass",
    "seed_grass",
    "poppy",
    "meadow_clover",
    "meadow_yarrow",
    "meadow_tussock",
];

/// Recognizes both open-meadow plants and the decorations reserved for shade and banks.
pub(super) fn is_habitat_decoration(block: &str) -> bool {
    OPEN_MEADOW.contains(&block)
        || matches!(block, "fern" | "fallen_branch" | "reed")
}

/// Places a flat grass surface across a vertical chunk boundary without trees, water or stones.
fn flat_meadow() -> WorldgenConfig {
    let mut config = settings(REFERENCE_SEED);
    config.height_spline = vec![[-1., 31.], [1., 31.]];
    config.detail_frequency = 0.;
    config.biome_frequency = 0.;
    config.sea_level = None;
    config.tree_chance = 0.;
    config.loose = None;
    config
}

/// A flat grass surface ends at a vertical chunk boundary under a seeded mosaic of plants and clearings.
#[test]
fn meadow_patches_survive_reversed_generation_across_chunk_faces() {
    let r = registry();
    let mut config = flat_meadow();
    let g = TerrainGenerator::new(config.clone(), &r).unwrap();
    let reverse = TerrainGenerator::new(config.clone(), &r).unwrap();
    let mut old_pack = config.clone();
    old_pack.habitats.as_mut().unwrap().meadow = None;
    let old = TerrainGenerator::new(old_pack, &r).unwrap();
    config.seed = 19;
    let other = TerrainGenerator::new(config, &r).unwrap();
    let mut differs = false;
    let mut counts = BTreeMap::new();
    let mut old_occupied = 0;
    let mut densities = [0_u8; 64];
    let mut yarrow_pairs = 0;
    let mut chunks = Vec::new();
    for cx in -1..1 {
        for cz in -1..1 {
            let base = ChunkPos(IVec3::new(cx, 0, cz));
            let above = ChunkPos(base.0 + IVec3::Y);
            let ground = g.generate(base);
            let plants = g.generate(above);
            let sparse = old.generate(above);
            differs |= plants != other.generate(above);
            for x in 0..32 {
                for z in 0..32 {
                    let p = IVec3::new(cx * 32 + x, 32, cz * 32 + z);
                    let local = ChunkPos::from_world(p).1;
                    let id = plants.get(local);
                    old_occupied +=
                        usize::from(sparse.get(local) != BlockId::AIR);
                    assert_eq!(
                        name_of(
                            &r,
                            ground.get(ChunkPos::from_world(p - IVec3::Y).1)
                        ),
                        "grass"
                    );
                    if id == BlockId::AIR {
                        continue;
                    }
                    let species = name_of(&r, id);
                    *counts.entry(species).or_insert(0_usize) += 1;
                    if species == "meadow_yarrow" && x > 0 {
                        let neighbor = ChunkPos::from_world(p - IVec3::X).1;
                        yarrow_pairs += usize::from(plants.get(neighbor) == id);
                    }
                    let patch = (p.x + 32) / 8 + 8 * ((p.z + 32) / 8);
                    densities[usize::try_from(patch).unwrap()] += 1;
                }
            }
            chunks.extend([(base, ground), (above, plants)]);
        }
    }
    let occupied = counts.values().sum::<usize>();
    eprintln!(
        "Open meadow across 4096 cells: {old_occupied} sparse, {occupied} mixed, {counts:?}"
    );
    for species in OPEN_MEADOW {
        assert!(
            counts.contains_key(species),
            "missing {species} in {counts:?}"
        );
    }
    assert!(
        (200..900).contains(&old_occupied),
        "packs without a meadow retain their sparse cover"
    );
    assert!(
        (3072..=3973).contains(&occupied),
        "expected 75–97% cover on open grassland, got {occupied}/4096"
    );
    assert!(
        densities.iter().any(|&n| n <= 32)
            && densities.iter().any(|&n| n >= 60),
        "expected clearings and patches: {densities:?}"
    );
    // A yarrow's neighbor is substantially likelier to be another yarrow than a random plant is.
    let yarrow = counts["meadow_yarrow"];
    assert!(
        yarrow_pairs * occupied > 2 * yarrow * yarrow,
        "{yarrow_pairs} neighboring pairs"
    );
    assert!(
        differs,
        "changing only the seed must change plant locations on a flat plain"
    );
    for (pos, expected) in chunks.into_iter().rev() {
        assert_eq!(reverse.generate(pos), expected, "{pos:?}");
    }
}

/// Mixed grassland keeps its species and clearings where an f32 cannot distinguish adjacent cells.
#[test]
fn distant_meadows_keep_their_species() {
    let r = registry();
    let g = TerrainGenerator::new(flat_meadow(), &r).unwrap();
    let mut world = World::from(&g);
    // Keep the last 64 cells inside both signed world limits.
    for (x, z) in [(1 << 27, 1 << 27), (i32::MAX - 63, i32::MIN)] {
        let mut species = BTreeSet::new();
        for dx in 0..64 {
            for dz in 0..64 {
                species.insert(name_of(
                    &r,
                    world.block(IVec3::new(x + dx, 32, z + dz)),
                ));
            }
        }
        for expected in OPEN_MEADOW.into_iter().chain(["air"]) {
            assert!(
                species.contains(expected),
                "missing {expected} at ({x}, {z}): {species:?}"
            );
        }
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
    let mut features = BTreeSet::new();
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
            assert!(!is_habitat_decoration(name_of(&r, old)));
            if is_habitat_decoration(name_of(&r, actual.get(local))) {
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
                },
                Biome::Desert | Biome::Snowy => assert_eq!(id, BlockId::AIR),
            }
        }
    }
    assert!(plants.iter().all(|&count| count > 0), "{plants:?}");
}

/// The natural plains around spawn retain open ground while most sunlit grass supports vegetation.
#[test]
fn open_natural_grassland_supports_dense_mixed_cover() {
    let r = registry();
    let g = TerrainGenerator::new(settings(REFERENCE_SEED), &r).unwrap();
    let mut world = World::from(&g);
    let mut eligible = 0;
    let mut plants = BTreeMap::new();
    for x in -32..32 {
        for z in -32..32 {
            if g.biome(x, z) != Biome::Plains {
                continue;
            }
            let floor = IVec3::new(x, g.surface_height(x, z), z);
            // Sample inland meadow only, excluding tree crowns, the shoreline and rock pickups.
            if name_of(&r, world.block(floor)) != "grass"
                || (1..=12).any(|dy| {
                    matches!(
                        name_of(&r, world.block(floor + IVec3::Y * dy)),
                        "leaves" | "birch_leaves" | "log" | "birch_log"
                    )
                })
                || (-4..=4).any(|dx| {
                    (-4..=4).any(|dz| g.water_column(x + dx, z + dz).is_some())
                })
            {
                continue;
            }
            let block = name_of(&r, world.block(floor + IVec3::Y));
            if matches!(block, "rock" | "flint") {
                continue;
            }
            eligible += 1;
            if block != "air" {
                assert!(
                    OPEN_MEADOW.contains(&block),
                    "unexpected {block} above {floor}"
                );
                *plants.entry(block).or_insert(0_usize) += 1;
            }
        }
    }
    let occupied: usize = plants.values().sum();
    eprintln!(
        "Natural spawn meadow: {occupied}/{eligible} occupied, {plants:?}"
    );
    assert!(
        eligible >= 2048 && occupied * 4 >= eligible * 3 && occupied < eligible
    );
    for species in OPEN_MEADOW {
        assert!(
            plants.contains_key(species),
            "missing {species} in {plants:?}"
        );
    }
}
