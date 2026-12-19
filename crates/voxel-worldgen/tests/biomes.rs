//! End-to-end checks against the same regional settings and material catalog as the game.
use glam::IVec3;
use std::path::Path;
use voxel_assets::ContentRules;
use voxel_block::{BlockId, Face};
use voxel_chunk::{Biome, ChunkPos};
use voxel_worldgen::{DistantResolution, TerrainGenerator, WorldgenConfig};

include!("fixtures/canopy.rs");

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

/// These sites cover all habitats on the shipping seed, including narrow reefs and ice caps.
#[test]
fn all_classes_are_reachable_in_one_world() {
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let sites = [
        (-5136, -5136), // Plains
        (-4912, -5120), // Forest
        (-4032, -5120), // Desert
        (-5104, -4752), // Snowy
        (4704, -5120),  // IceCap
        (-5088, -5104), // Taiga
        (-5088, -4768), // Tundra
        (-4176, -4640), // MixedForest
        (-4208, -4640), // Meadow
        (-2416, -5120), // Rainforest
        (-4112, -5120), // Savanna
        (-2512, -4688), // Badlands
        (-2096, -4672), // RedCanyon
        (208, -5136),   // Swamp
        (-4960, -5136), // Wetland
        (-5088, -5120), // RiverValley
        (4528, -4784),  // Lake
        (-4864, -5120), // ShallowOcean
        (-1552, -4656), // DeepOcean
        (-96, -5072),   // CoralReef
        (-4720, -5104), // Beach
        (-1952, -4976), // AlpineMeadow
        (-224, -4656),  // RockyMountain
        (-4384, 256),   // Glacier
    ];
    let mut water = std::collections::BTreeSet::new();
    assert_eq!(sites.len(), Biome::ALL.len());
    for (biome, (x, z)) in Biome::ALL.into_iter().zip(sites) {
        assert_eq!(g.biome(x, z), biome, "at {x},{z}");
        water.insert(g.config().biome_colors.as_ref().unwrap()[biome].water);
    }
    assert!(water.len() >= 16);
}

/// These photographed sites exercise site selection, erosion, and the final
/// tree pass as well as the plant trials. Frost follows the support block.
#[test]
fn wild_plants_survive_the_complete_terrain_pipeline() {
    let (rules, config) = pack();
    let registry = &rules.blocks.0;
    let g = TerrainGenerator::new(config, registry).unwrap();
    let block = |point| {
        let (pos, local) = ChunkPos::from_world(point);
        g.generate(pos).get(local)
    };
    for (x, z, species, snow) in [
        (1757, -1078, "PinkFlower", false),
        (-2371, -5116, "WhiteFlower", false),
        (1735, -1117, "Sunflower", false),
        (-2917, -952, "TallSavannaGrass", false),
        (-5163, -4704, "RedFlower", true),
        (-5173, -4624, "ShortGrass", true),
    ] {
        let ground = IVec3::new(x, g.surface_height(x, z), z);
        let id = block(ground + IVec3::Y);
        assert_eq!(registry.property(id, "source_sprite"), Some(species));
        let plant = registry.state(id).plant.expect("volume model");
        assert_eq!(registry.state(block(ground)).snow_cover, snow);
        assert!(!snow || plant.snow.is_some());
    }
}

/// TERRAIN_REVISION 14 fixtures at negative Z cover supports directly above a
/// vertical chunk seam and chains split across a seam, including one that ends
/// above a ground plant, across all four hanging sprites and leaf holders.
#[test]
fn canopy_plants_are_supported_in_either_generation_order() {
    let (rules, config) = pack();
    let registry = &rules.blocks.0;
    let ascending = TerrainGenerator::new(config.clone(), registry).unwrap();
    let descending = TerrainGenerator::new(config, registry).unwrap();
    for (top, holder, sprite, length, ground_plant) in [
        (LIANA_TOP, "chestnut_leaves", "Liana", 4, false),
        // The chain crosses the seam below its support and ends on a ground plant.
        (IVec3::new(1938, 160, -928), "oak_leaves", "Liana", 4, true),
        (
            IVec3::new(3847, 159, -2533),
            "mangrove_leaves",
            "Liana",
            2,
            false,
        ),
        (
            IVec3::new(-2252, 162, -5256),
            "mangrove_leaves",
            "Liana",
            3,
            false,
        ),
        (
            IVec3::new(1889, 142, -1366),
            "mangrove_leaves",
            "EnsnaringVines",
            1,
            false,
        ),
        (
            IVec3::new(-2364, 160, -5161),
            "birch_leaves",
            "Liana",
            4,
            false,
        ),
        (
            IVec3::new(-2543, 195, -4929),
            "kapok_leaves",
            "Liana",
            4,
            false,
        ),
        (
            IVec3::new(3907, 159, -2939),
            "kapok_leaves",
            "CeilingJungleLeafyPlant",
            1,
            false,
        ),
        (
            IVec3::new(3773, 163, -2533),
            "birch_leaves",
            "Beehive",
            1,
            false,
        ),
        (
            IVec3::new(1736, 169, -1140),
            "oak_leaves",
            "Beehive",
            1,
            false,
        ),
    ] {
        let bottom = top - IVec3::Y * length;
        let lo = ChunkPos::from_world(bottom).0;
        let hi = ChunkPos::from_world(top + IVec3::Y).0;
        let lower = ascending.generate(lo);
        let upper = ascending.generate(hi);
        assert_eq!(upper, descending.generate(hi));
        assert_eq!(lower, descending.generate(lo));
        let block = |cell| {
            let (pos, local) = ChunkPos::from_world(cell);
            if pos == lo {
                lower.get(local)
            } else {
                upper.get(local)
            }
        };
        assert_eq!(
            registry.block_of(block(top + IVec3::Y)).name.path(),
            holder
        );
        for depth in 0..length {
            let cell = top - IVec3::Y * depth;
            let id = block(cell);
            assert_eq!(
                registry.property(id, "source_sprite"),
                Some(sprite),
                "{cell}"
            );
            assert!(matches!(registry.support(id), Some((Face::Up, _))));
            assert!(
                registry
                    .is_supported(id, |side| Some(block(cell + side.normal())))
            );
        }
        // The first shoot ends immediately above a pre-existing ground plant.
        if ground_plant {
            assert!(registry.state(block(bottom)).plant.is_some());
            assert_eq!(bottom.y, ascending.surface_height(top.x, top.z) + 1);
        } else {
            assert_eq!(block(bottom), BlockId::AIR);
        }
    }
}

/// The root lies on a vertical chunk seam. Water and the reed must both
/// survive materialization even when the riverbed is in the lower chunk.
#[test]
fn river_reed_occupies_an_overlay_at_a_chunk_boundary() {
    let (rules, config) = pack();
    let registry = &rules.blocks.0;
    let g = TerrainGenerator::new(config, registry).unwrap();
    let root = IVec3::new(1313, 160, -1262);
    assert_eq!(g.surface_height(root.x, root.z), root.y - 1);
    assert_eq!(
        g.water_at(root.x, root.z),
        Some((voxel_worldgen::WaterBody::River, root.y))
    );
    let (pos, local) = ChunkPos::from_world(root);
    let chunk = g.generate(pos);
    assert!(registry.state(chunk.get(local)).fluid.is_some());
    let plants = chunk.visuals().expect("river plants");
    // The other cells in the same freshwater reach must not draw ocean kelp.
    for (index, plant) in plants.entries() {
        let p = voxel_chunk::LocalPos::from_index(usize::from(index)).unwrap();
        let pt = pos.origin() + p.as_ivec3();
        if let Some((voxel_worldgen::WaterBody::River, _)) =
            g.water_at(pt.x, pt.z)
        {
            assert_eq!(
                registry.property(plant, "source_sprite"),
                Some("Reed"),
                "{pt}"
            );
        }
    }
    let (_, id) = plants
        .entries()
        .find(|(index, _)| usize::from(*index) == local.index())
        .expect("rooted in the first layer of water");
    assert_eq!(registry.property(id, "source_sprite"), Some("Reed"));
    assert!(registry.state(id).plant.is_some());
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

/// Canyon bands support the local loose rocks, but cannot carry ore nuggets or legacy debris.
#[test]
fn badlands_keep_dead_bushes_and_local_loose_rocks() {
    let (rules, config) = pack();
    let registry = &rules.blocks.0;
    let g = TerrainGenerator::new(config, registry).unwrap();
    // Resolve the nine legal states instead of accepting arbitrary loose sprites.
    let loose = voxel_worldgen::Rock::ALL.map(|rock| {
        registry
            .state_by_name(&format!("loose_{}", rock.key()))
            .unwrap()
    });
    let mut bushes = 0;
    let mut stones = 0;
    let mut chunks = std::collections::HashMap::new();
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
            let id = chunks
                .entry(pos)
                .or_insert_with(|| g.generate(pos))
                .get(local);
            if loose.contains(&id) {
                stones += 1;
            } else if id != BlockId::AIR {
                assert_eq!(
                    registry.property(id, "source_sprite"),
                    Some("DeadBush"),
                    "unexpected surface feature {} at ({x}, {z})",
                    registry.state_name(id)
                );
                bushes += 1;
            }
        }
    }
    assert!(bushes > 0, "expected native dead bushes");
    assert!(stones > 0, "expected loose rocks above canyon bands");
}

/// A red cliff is a stack of registered materials at absolute heights, including across
/// vertical slice boundaries. Both red habitats use the same ordering and thickness.
#[test]
fn canyon_bands_are_real_blocks_aligned_across_chunk_boundaries() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    // Isolate the first local rock from both cave carving and ore replacement.
    config.ores.clear();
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
    let (band_count, period) = (config.blocks.strata.len(), expected.len());
    assert_eq!((band_count, period), (18, 48));
    let g = TerrainGenerator::new(config, registry).unwrap();
    // The two provinces expose different rocks at depth 48, neither the fallback granite.
    for (x, z, biome, rock) in [
        (-2512, -4688, Biome::Badlands, "marble_raw"),
        (-2096, -4672, Biome::RedCanyon, "slate_raw"),
    ] {
        assert_eq!(g.biome(x, z), biome);
        let top = g.surface_height(x, z);
        let period = i32::try_from(period).unwrap();
        let mut layers = std::collections::HashMap::new();
        for y in (top - period)..=top {
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            let chunk = layers.entry(pos).or_insert_with(|| g.generate(pos));
            let state = chunk.get(local);
            if y == top - period {
                assert_eq!(registry.block_of(state).name.path(), rock);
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

/// An abundant mineral must stop at the canyon cover even when all three underlying rocks match.
#[test]
fn veins_stop_at_the_last_terracotta_band() {
    use voxel_worldgen::Rock;

    let (rules, mut config) = pack();
    let blocks = &rules.blocks.0;
    config.cave_threshold = 0.;
    config.ores.retain(|o| o.salt == 1320);
    let w = &mut config.ores[0].windows[0];
    w.rarity = 1;
    w.density = 1.;
    w.size = 32;
    w.half_height = Some(64);
    w.min_depth = 0;
    w.max_depth = 96;
    let geology = config.geology.as_mut().unwrap();
    geology.basin = [[Rock::Limestone; 3]; 3];
    geology.mountain = [[Rock::Limestone; 3]; 2];
    geology.craton = [[Rock::Limestone; 3]; 2];
    let terrain = TerrainGenerator::new(config, blocks).unwrap();
    let ore = blocks
        .state_by_name("ore_lapis_lazuli[host=limestone]")
        .unwrap();
    for (x, z) in [(-2512, -4688), (-2096, -4672)] {
        let top = terrain.surface_height(x, z);
        let mut slices = std::collections::HashMap::new();
        for depth in 0..=48 {
            let y = top - depth;
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            let chunk =
                slices.entry(pos).or_insert_with(|| terrain.generate(pos));
            let expected = if depth == 48 {
                ore
            } else {
                terrain.strata()[y.rem_euclid(48) as usize]
            };
            assert_eq!(chunk.get(local), expected, "at ({x}, {y}, {z})");
        }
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

/// Tiles share the exact height, water and material with their neighbors and the near field.
/// Sampling the far skyline must not create a stack of authoritative chunks.
#[test]
fn horizon_matches_near_terrain_on_both_sides_of_a_negative_seam() {
    use glam::IVec2;
    use voxel_worldgen::DistantTile;
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let key = IVec2::new(-5, 2);
    let left = g.sample_horizon(key, DistantResolution::Coarse).unwrap();
    let right = g
        .sample_horizon(key + IVec2::X, DistantResolution::Coarse)
        .unwrap();
    let below = g
        .sample_horizon(key + IVec2::Y, DistantResolution::Coarse)
        .unwrap();
    let side = DistantTile::SIDE;
    for (l, r) in left
        .points
        .chunks_exact(side)
        .zip(right.points.chunks_exact(side))
    {
        assert_eq!(l.last(), r.first());
    }
    assert_eq!(
        left.points.chunks_exact(side).last(),
        below.points.chunks_exact(side).next()
    );
    let origin = key * DistantTile::SIZE;
    for (i, point) in left.points.iter().enumerate() {
        let p = origin
            + IVec2::new((i % side) as i32, (i / side) as i32)
                * DistantTile::STEP;
        let (surface, biome) = g.habitat_at(p.x, p.y);
        assert_eq!(point.biome, biome);
        assert_eq!(point.height, surface.top());
    }
    assert!(g.resident_tile((origin.x / 32, origin.y / 32)).is_none());
    assert!(
        g.sample_horizon(IVec2::splat(i32::MAX), DistantResolution::Coarse)
            .is_none()
    );
    assert!(
        g.sample_horizon(
            IVec2::splat(i32::MIN / DistantTile::SIZE),
            DistantResolution::Coarse
        )
        .is_some()
    );
    assert!(
        g.sample_horizon(
            IVec2::splat(i32::MAX / DistantTile::SIZE),
            DistantResolution::Coarse
        )
        .is_some()
    );
}

/// All shipped species must appear in the landscape. Follow one tree per
/// species across the LOD boundary and compare registry identities, not colours.
#[test]
fn horizon_uses_the_same_root_species_as_voxel_woodland() {
    use glam::IVec2;
    use voxel_worldgen::DistantTile;
    let (rules, config) = pack();
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config, blocks).unwrap();
    let families = &g.config().blocks.woodland;
    let mut visited = std::collections::BTreeSet::new();
    // A coast, a boreal grove, wetlands and mixed woodland on the shipped seed.
    for (x, z) in [(-10, -7), (-15, -10), (8, -5), (-1, -18)] {
        let key = IVec2::new(x, z);
        let origin = key * DistantTile::SIZE;
        let tile = g.sample_horizon(key, DistantResolution::Coarse).unwrap();
        for tree in tile.trees {
            assert!((0..DistantTile::SIZE).contains(&tree.base.x));
            assert!((0..DistantTile::SIZE).contains(&tree.base.z));
            let log = &blocks.block_of(tree.bark).name;
            let name = log.path().strip_suffix("_log").expect("species log");
            let pair = &families[name];
            assert_eq!(*log, pair.log);
            assert_eq!(blocks.block_of(tree.leaves).name, pair.leaves);
            assert_eq!(blocks.block_of(tree.cap).name, pair.leaves);
            if visited.insert(name) {
                let p = tree.base + IVec3::new(origin.x, 0, origin.y);
                let (chunk, local) = ChunkPos::from_world(p);
                assert_eq!(
                    g.generate(chunk).get(local),
                    tree.bark,
                    "{name} at {p}"
                );
            }
        }
    }
    assert_eq!(visited, families.keys().map(String::as_str).collect());
}

/// Fail an invalid pack before any background worker could generate wrong drops.
#[test]
fn incomplete_or_aliased_species_cannot_fall_back_to_oak() {
    let (rules, config) = pack();
    let mut missing = config.clone();
    missing.blocks.woodland.remove("larch");
    let mut shared_log = config.clone();
    shared_log.blocks.woodland.get_mut("pine").unwrap().log =
        config.blocks.woodland["oak"].log.clone();
    let mut shared_foliage = config.clone();
    shared_foliage
        .blocks
        .woodland
        .get_mut("cherry")
        .unwrap()
        .leaves = config.blocks.woodland["oak"].leaves.clone();
    for (bad, reason) in [
        (missing, "woodland.larch"),
        (shared_log, "oak_log"),
        (shared_foliage, "oak_leaves"),
    ] {
        let err = TerrainGenerator::new(bad, &rules.blocks.0)
            .err()
            .expect("reject ambiguous tree material");
        assert!(err.to_string().contains(reason), "{err}");
    }
}

/// Refinement must preserve the sky occluders, colors, roots and both signed seams.
#[test]
fn nested_horizon_grids_share_their_lattice_and_tree_owners() {
    use glam::IVec2;
    use voxel_worldgen::DistantTile;
    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let key = IVec2::new(-5, -1);
    let coarse = g.sample_horizon(key, DistantResolution::Coarse).unwrap();
    let fine = g.sample_horizon(key, DistantResolution::Fine).unwrap();
    let side = fine.resolution.side();
    assert_eq!(side, 2 * DistantTile::SIDE - 1);
    assert_eq!(fine.trees, coarse.trees);
    assert!(!fine.trees.is_empty());
    let shared = fine
        .points
        .chunks_exact(side)
        .step_by(2)
        .flat_map(|row| row.iter().step_by(2));
    assert!(shared.eq(&coarse.points));
    for dir in [IVec2::X, IVec2::Y] {
        let neighbor = g
            .sample_horizon(key + dir, DistantResolution::Fine)
            .unwrap();
        let (step, offset) = if dir == IVec2::X {
            (side, side - 1)
        } else {
            (1, side * (side - 1))
        };
        let edge = fine.points.iter().skip(offset).step_by(step).take(side);
        let adjacent = neighbor.points.iter().step_by(step).take(side);
        assert!(edge.eq(adjacent));
    }
    // Check inserted samples against the regular point queries on both cell diagonals.
    for (i, point) in fine.points.iter().enumerate().step_by(47) {
        let p = key * DistantTile::SIZE
            + IVec2::new((i % side) as i32, (i / side) as i32)
                * fine.resolution.step();
        let (surface, biome) = g.habitat_at(p.x, p.y);
        assert_eq!(point.biome, biome);
        assert_eq!(point.height, surface.top());
        if point.stratified {
            assert_eq!(
                Some(&point.state),
                g.strata()
                    .get(point.height.rem_euclid(g.strata().len() as i32)
                        as usize)
            );
        }
    }
}

/// Real coal exposures cross this tile's nested grids. Both negative region edges carry rock.
#[test]
fn nested_horizon_rock_cuts() {
    use glam::{I64Vec2, IVec2};
    use voxel_chunk::Chunk;
    use voxel_worldgen::DistantTile;

    let (rules, mut config) = pack();
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config.clone(), blocks).unwrap();
    let key = IVec2::new(-2, -19);
    let coarse = g.sample_horizon(key, DistantResolution::Coarse).unwrap();
    let fine = g.sample_horizon(key, DistantResolution::Fine).unwrap();
    let side = fine.resolution.side();
    for (dir, stride, offset) in
        [(IVec2::X, side, side - 1), (IVec2::Y, 1, side * (side - 1))]
    {
        let neighbor = g
            .sample_horizon(key + dir, DistantResolution::Fine)
            .unwrap();
        let edge = fine.points.iter().skip(offset).step_by(stride).take(side);
        assert!(edge.clone().step_by(2).any(|point| point.rock.is_some()));
        assert!(edge.eq(neighbor.points.iter().step_by(stride).take(side)));
    }
    // Horizon sampling must not populate any near stack, including those on the high edges.
    let origin = key.as_i64vec2() * i64::from(DistantTile::SIZE);
    let first = (origin / i64::from(Chunk::SIZE)).as_ivec2();
    let span = DistantTile::SIZE / Chunk::SIZE;
    for z in 0..=span {
        for x in 0..=span {
            assert!(g.resident_tile((first.x + x, first.y + z)).is_none());
        }
    }

    // Compare each exposed host to actual unmineralized ground. Keep real veins on the other
    // generator to prove this includes ore that must never leak into the distant state.
    config.ores.clear();
    let bare = TerrainGenerator::new(config.clone(), blocks).unwrap();
    assert_eq!(
        coarse,
        bare.sample_horizon(key, DistantResolution::Coarse).unwrap()
    );
    // Only the deep interface probes need an extra reference with no cave voids.
    config.cave_threshold = 0.;
    let solid = TerrainGenerator::new(config, blocks).unwrap();
    let mut chunks = std::collections::HashMap::new();
    let mut deep = std::collections::HashMap::new();
    let (mut cliffs, mut exposures, mut interfaces) = (0, 0, 0);
    let nested = fine
        .points
        .chunks_exact(side)
        .step_by(2)
        .flat_map(|row| row.iter().step_by(2));
    for (i, (fine, coarse)) in nested.zip(&coarse.points).enumerate() {
        assert_eq!(fine.rock, coarse.rock);
        assert_eq!(fine.state, coarse.state);
        assert_eq!(
            fine.rock.is_some(),
            blocks.block_of(fine.state).name.path().ends_with("_raw")
        );
        let Some(rock) = fine.rock else { continue };
        cliffs += 1;
        assert!(!fine.stratified);
        let [upper, lower] = rock.cuts;
        assert!(upper > lower);
        let offset = I64Vec2::new(
            (i % DistantTile::SIDE) as i64,
            (i / DistantTile::SIDE) as i64,
        );
        let [x, z] = (origin + offset * i64::from(DistantTile::STEP))
            .as_ivec2()
            .to_array();
        let (pos, local) = ChunkPos::from_world(IVec3::new(x, fine.height, z));
        let (natural, plain) = chunks
            .entry(pos)
            .or_insert_with(|| (g.generate(pos), bare.generate(pos)));
        let bare_state = plain.get(local);
        assert_eq!(fine.state, bare_state);
        if let Some(host) = blocks.property(natural.get(local), "host") {
            assert_eq!(
                blocks.block_of(bare_state).name.path(),
                format!("{host}_raw")
            );
            exposures += 1;
        } else {
            assert_eq!(natural.get(local), bare_state);
        }
        // Require two visible changes of material. The exact cut belongs to the lower layer.
        let [top, middle, bottom] = rock.rocks;
        if fine.height > upper && top != middle && middle != bottom {
            interfaces += 2;
            for (y, expected) in [
                (upper + 1, top),
                (upper, middle),
                (lower + 1, middle),
                (lower, bottom),
            ] {
                let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
                let chunk =
                    deep.entry(pos).or_insert_with(|| solid.generate(pos));
                assert_eq!(
                    blocks.block_of(chunk.get(local)).name.path(),
                    format!("{}_raw", expected.key()),
                    "at ({x}, {y}, {z})"
                );
            }
        }
    }
    eprintln!(
        "{key}: {cliffs} bare points, {exposures} ore exposures, {interfaces} buried interfaces"
    );
    assert!(exposures > 0);
    assert!(interfaces > 0);
}

/// Water, gravel and terracotta conceal layers, and single-stone packs never request them.
#[test]
fn horizon_cover_masks_rock_layers() {
    use glam::IVec2;
    use voxel_worldgen::DistantTile;

    let (rules, mut config) = pack();
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config.clone(), blocks).unwrap();
    let sample = |generator: &TerrainGenerator, p: IVec2| {
        let size = IVec2::splat(DistantTile::SIZE);
        let tile = generator
            .sample_horizon(p.div_euclid(size), DistantResolution::Coarse)
            .unwrap();
        let local = (p.rem_euclid(size) / DistantTile::STEP).as_uvec2();
        tile.points[local.y as usize * DistantTile::SIDE + local.x as usize]
    };
    let water = sample(&g, IVec2::new(-4864, -5120));
    assert_eq!(Some(water.height), g.config().sea_level);
    assert!(blocks.state(water.state).fluid.is_some());
    let beach = sample(&g, IVec2::new(-4720, -5104));
    assert_eq!(beach.state, blocks.state_by_name("shale_gravel").unwrap());
    let bands = sample(&g, IVec2::new(-2512, -4688));
    assert!(bands.stratified);
    assert_eq!(
        bands.state,
        g.strata()[bands.height.rem_euclid(48) as usize]
    );
    config.ores.clear();
    config.geology = None;
    config.blocks.stone = "horizon:veloren_rock".parse().unwrap();
    let single = TerrainGenerator::new(config, blocks).unwrap();
    let cliff = sample(&single, IVec2::new(-224, -4656));
    assert_eq!(cliff.state, blocks.state_by_name("veloren_rock").unwrap());
    for point in [water, beach, bands, cliff] {
        assert!(point.rock.is_none());
    }
}
