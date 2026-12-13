//! End-to-end checks against the same regional settings and material catalog as the game.
use glam::IVec3;
use std::path::Path;
use voxel_assets::ContentRules;
use voxel_chunk::{Biome, BiomeTile, ChunkPos};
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

/// Reference locations were sampled from the shipping seed, including rare reefs and ice caps.
#[test]
fn all_classes_are_reachable_in_one_world() {
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let sites = [
        (-4112, -4704),
        (-5024, -5120),
        (-4016, -5120),
        (-5104, -4832),
        (4704, -5120),
        (-5120, -5120),
        (-5104, -4816),
        (-5072, -5120),
        (-4112, -4848),
        (-2288, -5040),
        (-4176, -5120),
        (-2464, -4720),
        (-2272, -4784),
        (240, -5104),
        (-5088, -5120),
        (-4992, -5120),
        (400, -4624),
        (-4928, -5120),
        (-1552, -4736),
        (-4256, -5120),
        (-4944, -5120),
        (2528, -4800),
        (-144, -4672),
        (4976, -4880),
    ];
    let mut water = std::collections::BTreeSet::new();
    for (biome, (x, z)) in Biome::ALL.into_iter().zip(sites) {
        assert_eq!(g.biome(x, z), biome, "at {x},{z}");
        water.insert(g.biome_colors(x, z).unwrap().water);
    }
    assert!(water.len() >= 16);
}

/// IDs are precise even at negative edges. Colors use the exact world-aligned shader sample.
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
        let grid = tile.colors.unwrap();
        for z in 0..32 {
            for x in 0..32 {
                let (wx, wz) = (key.0 * 32 + x, key.1 * 32 + z);
                assert_eq!(tile.at(wx, wz), g.biome(wx, wz));
                if x % BiomeTile::SPACING == 0 && z % BiomeTile::SPACING == 0 {
                    let index = (x / 4 + 8 * (z / 4)).cast_unsigned() as usize;
                    let expected: voxel_chunk::BiomeTints =
                        g.biome_colors(wx, wz).unwrap().into();
                    assert_eq!(grid[index], expected);
                }
            }
        }
    }
}

/// Missing palettes retain classifications and never silently substitute a single tint.
#[test]
fn packs_without_colors_omit_the_tint_grid() {
    let (rules, mut config) = pack();
    config.biome_colors = None;
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    assert_eq!(g.biome_colors(0, 0), None);
    assert_eq!(g.erosion_cache_stats().builds, 0);
    assert!(g.biome_tile(ChunkPos::default()).unwrap().colors.is_none());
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
