//! End-to-end checks against the same regional settings and material catalog as the game.
use glam::IVec3;
use std::path::Path;
use voxel_assets::ContentRules;
use voxel_chunk::{Biome, ChunkPos};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

/// Load the actual registry and keep all configured ecological roles enabled.
fn pack() -> (ContentRules, WorldgenConfig) {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("load real content");
    let config = serde_json::from_str(&rules.worldgen.0)
        .expect("regional configuration");
    (rules, config)
}

/// Revision-four sites cover all habitats on the shipping seed, including narrow reefs and ice caps.
#[test]
fn all_classes_are_reachable_in_one_world() {
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let sites = [
        (-4112, -4704),
        (-5024, -5120),
        (-4016, -5120),
        (-5144, -4816),
        (4704, -5120),
        (-5112, -5112),
        (-5120, -4824),
        (-5088, -5144),
        (-4112, -4840),
        (-2296, -5032),
        (-4176, -5120),
        (-2432, -4696),
        (-2272, -4784),
        (240, -5104),
        (-5088, -5120),
        (-4992, -5120),
        (400, -4624),
        (-4928, -5120),
        (-1560, -4728),
        (-4256, -5120),
        (-4944, -5120),
        (2536, -4784),
        (-144, -4672),
        (4976, -4872),
    ];
    let mut water = std::collections::BTreeSet::new();
    for (biome, (x, z)) in Biome::ALL.into_iter().zip(sites) {
        assert_eq!(g.biome(x, z), biome, "at {x},{z}");
        water.insert(g.config().biome_colors.as_ref().unwrap()[biome].water);
    }
    assert!(water.len() >= 16);
}

/// The complete ID grid is precise even along negative chunk edges.
#[test]
fn tiles_match_point_queries_and_reuse_all_layers() {
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    for key in [(-17, 0), (-1, -1), (0, 0), (15, 16)] {
        assert!(g.resident_tile(key).is_none());
        let pos = ChunkPos(IVec3::new(key.0, 7, key.1));
        let tile = g.biome_tile(pos).unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &tile,
            &g.biome_tile(ChunkPos(pos.0 + IVec3::Y)).unwrap()
        ));
        for z in 0..32 {
            for x in 0..32 {
                let (wx, wz) = (key.0 * 32 + x, key.1 * 32 + z);
                assert_eq!(tile.at(wx, wz), g.biome(wx, wz));
            }
        }
    }
}

/// Missing palettes retain classifications and never silently substitute a single tint.
#[test]
fn packs_without_colors_still_classify_biomes() {
    let (rules, mut config) = pack();
    config.biome_colors = None;
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    assert!(g.config().biome_colors.is_none());
    assert_eq!(g.erosion_cache_stats().builds, 0);
    assert_eq!(
        g.biome_tile(ChunkPos::default()).unwrap().at(0, 0),
        g.biome(0, 0)
    );
}

/// Metadata must never wrap across either horizontal boundary or simulate invalid layers.
#[test]
fn invalid_chunk_coordinates_cannot_alias_a_real_biome_tile() {
    let (rules, config) = pack();
    let terrain = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let size = voxel_chunk::Chunk::SIZE;
    let lo = i32::MIN / size;
    let hi = i32::MAX / size;
    for point in [
        IVec3::X * (hi + 1),
        IVec3::Z * (lo - 1),
        IVec3::X * (lo - 1),
        IVec3::Z * (hi + 1),
        IVec3::Y * ChunkPos::MAX_Y,
        IVec3::Y * (ChunkPos::MIN_Y - 1),
    ] {
        assert!(terrain.biome_tile(ChunkPos(point)).is_none());
    }
    assert_eq!(terrain.erosion_cache_stats().builds, 0);
    for edge in [lo, hi] {
        assert!(
            terrain
                .biome_tile(ChunkPos(IVec3::new(edge, 0, edge)))
                .is_some()
        );
    }
}

/// Check actual generated states in the arid patch that used to suppress every dead bush.
#[test]
fn badlands_contain_both_litter_and_dead_bushes() {
    let (rules, config) = pack();
    let registry = &rules.blocks.0;
    let g = TerrainGenerator::new(config, registry).unwrap();
    let (mut bushes, mut rocks) = (0, 0);
    for z in -896..-832 {
        for x in 2880..2944 {
            if g.biome(x, z) != Biome::Badlands {
                continue;
            }
            let (pos, local) = ChunkPos::from_world(IVec3::new(
                x,
                g.surface_height(x, z) + 1,
                z,
            ));
            let id = g.generate(pos).get(local);
            bushes += usize::from(
                registry.property(id, "source_sprite") == Some("DeadBush"),
            );
            rocks += usize::from(registry.is_loose(id));
        }
    }
    assert!(
        bushes > 0 && rocks > bushes,
        "bushes={bushes}, rocks={rocks}"
    );
}

/// A red cliff is a stack of registered materials at absolute heights, including across
/// vertical slice boundaries. Both red habitats use the same ordering and thickness.
#[test]
fn canyon_bands_are_real_blocks_aligned_across_chunk_boundaries() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    // Keep the reference column solid so every horizon can be checked.
    config.cave_threshold = 0.;
    let expected: Vec<_> = config
        .blocks
        .strata
        .iter()
        .flat_map(|band| {
            let kind = registry.block_by_id(&band.block).unwrap();
            std::iter::repeat_n(
                registry.default_state(kind),
                usize::from(band.thickness.get()),
            )
        })
        .collect();
    assert_eq!(
        expected
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        5
    );
    let g = TerrainGenerator::new(config, registry).unwrap();
    for (x, z, biome) in [
        (-2432, -4696, Biome::Badlands),
        (-2272, -4784, Biome::RedCanyon),
    ] {
        assert_eq!(g.biome(x, z), biome);
        let top = g.surface_height(x, z);
        let period = i32::try_from(expected.len()).unwrap();
        let mut layers = std::collections::HashMap::new();
        for y in (top - period)..=top {
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            let chunk = layers.entry(pos).or_insert_with(|| g.generate(pos));
            let state = chunk.get(local);
            if y == top - period {
                assert_eq!(
                    &registry.block_of(state).name,
                    &g.config().blocks.stone
                );
            } else {
                assert_eq!(
                    state,
                    expected[y.rem_euclid(period) as usize],
                    "{biome:?} at {y}"
                );
            }
        }
        assert!(layers.len() > 1);
    }
}

/// Neighboring dry blocks in the same minimum patch cannot be independently dithered.
/// Check two sides of both negative chunk and region seams without moving any water.
#[test]
fn dry_habitats_have_no_isolated_columns() {
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    for (x, z) in [(-5120, -4864), (-4972, -4412), (0, 0), (512, -512)] {
        for dz in (-48..48).step_by(2) {
            for dx in (-48..48).step_by(2) {
                let mut land = None;
                for (a, b) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                    let (wx, wz) = (x + dx + a, z + dz + b);
                    let tile = g
                        .biome_tile(
                            ChunkPos::from_world(IVec3::new(wx, 0, wz)).0,
                        )
                        .unwrap();
                    let id = tile.at(wx, wz);
                    match g.water_at(wx, wz) {
                        Some((voxel_worldgen::WaterBody::River, _)) => {
                            assert_eq!(id, Biome::RiverValley)
                        },
                        Some((voxel_worldgen::WaterBody::Lake, _)) => {
                            assert_eq!(id, Biome::Lake)
                        },
                        Some(_) => assert!(matches!(
                            id,
                            Biome::ShallowOcean
                                | Biome::DeepOcean
                                | Biome::CoralReef
                        )),
                        None => assert_eq!(
                            *land.get_or_insert(id),
                            id,
                            "split dry patch at {wx},{wz}"
                        ),
                    }
                }
            }
        }
    }
}
