//! Exercise the playable pack without a provider, a prebuilt map, or a user save.
use bevy::math::{IVec3, Vec3};
use std::{path::Path, sync::Barrier};
use voxel_assets::ContentRules;
use voxel_block::{Aabb, BlockId, ViewMedium};
use voxel_chunk::ChunkPos;
use voxel_core::WorldSeed;
use voxel_physics::PlayerMotion;
use voxel_world::{Generator, Rock};
use voxel_worldgen::GeneratorVersion;

/// Compile the actual pack so the tests cover the same configuration as the client and server.
fn generator(seed: i32) -> Generator {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("load bundled pack");
    let generator = Generator::from_settings(
        &rules.worldgen,
        &rules.blocks.0,
        Some(WorldSeed(seed)),
    )
    .expect("compile regional terrain");
    assert_eq!(
        generator.config().generator_version,
        GeneratorVersion::Regional
    );
    generator
}

/// Sample an entire island of columns rather than relying on one dry point.
#[test]
fn regional_terrain_continues_beyond_all_four_former_coasts() {
    let g = generator(-1980697397);
    assert_eq!(g.0.erosion_cache_stats().builds, 0);
    for (x, z) in [
        (32768, 0),
        (-32768, 0),
        (0, 32768),
        (0, -32768),
        (1_800_000_000, -1_700_000_000),
    ] {
        let mut heights = std::collections::BTreeSet::new();
        let mut land = None;
        for i in 0..24 {
            let p = (x + 113 * i, z - 83 * i);
            let s = g.surface_at(p.0, p.1);
            heights.insert(s.ground);
            if s.water.is_none() {
                land = Some((p, s.ground));
            }
        }
        assert!(heights.len() > 6, "flat terrain near {x},{z}");
        let ((x, z), y) = land.expect("no land beyond the old edge");
        let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
        assert_ne!(g.generate(pos).get(local), voxel_block::BlockId::AIR);
    }
}

/// Independent schedules must see identical seams, even after dropping cached regions.
#[test]
fn concurrent_generation_and_revisits_are_identical() {
    let g = generator(20261128);
    let coordinates = [
        (-513, -1),
        (-512, 0),
        (-1, -1),
        (0, 0),
        (511, 511),
        (512, 512),
        (16384, 0),
        (-16385, 0),
    ];
    let sample = |g: &Generator, (x, z)| {
        let s = g.surface_at(x, z);
        let p = ChunkPos::from_world(IVec3::new(x, s.ground, z)).0;
        (s, g.generate(p))
    };
    let barrier = Barrier::new(coordinates.len());
    let results = std::thread::scope(|scope| {
        let handles = coordinates.map(|p| {
            let b = &barrier;
            let g = &g;
            scope.spawn(move || {
                b.wait();
                sample(g, p)
            })
        });
        handles.map(|h| h.join().unwrap())
    });
    let other = generator(20261128);
    for (&p, expected) in coordinates.iter().zip(&results).rev() {
        assert_eq!(&sample(&other, p), expected);
        assert_eq!(&sample(&g, p), expected);
    }
}

/// Startup work is independent of the distance to the origin and of the number of vertical slices.
#[test]
fn vertical_slices_reuse_the_same_surface_work() {
    let g = generator(i32::MIN);
    let p = IVec3::new(-42000, 0, 49000);
    let first = g.generate(ChunkPos(p));
    let stats = g.0.erosion_cache_stats();
    assert_eq!(stats.builds, 1);
    for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
        let layer = g.generate(ChunkPos(p.with_y(y)));
        if y == 0 {
            assert_eq!(layer, first);
        }
    }
    assert_eq!(g.0.erosion_cache_stats(), stats);
}

/// Rebuilding discarded regions must not depend on retained tiles or grow the cache with distance.
#[test]
fn eviction_and_full_signed_coordinates_preserve_seeded_terrain() {
    let g = generator(-827314);
    let first = g.surface_at(0, 0);
    for i in 1..=110 {
        let _ = g.surface_at(i * 1_000_003, -i * 1_000_033);
    }
    let before = g.0.erosion_cache_stats();
    assert_eq!(before.entries, 96);
    assert_eq!(g.surface_at(0, 0), first);
    assert_eq!(g.0.erosion_cache_stats().builds, before.builds + 1);
    for (x, z) in [(i32::MIN, i32::MAX), (i32::MAX, i32::MIN)] {
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(x, g.surface_at(x, z).ground, z));
        assert_ne!(g.generate(pos).get(local), voxel_block::BlockId::AIR);
    }
}

/// Classify a broad coastline and verify each kind of water against the materialized slice.
#[test]
fn surface_queries_agree_with_real_materials_and_water_depths() {
    use voxel_worldgen::WaterBody;
    let g = generator(20261128);
    let mut samples = [None; 4];
    let mut count = [0; 4];
    let mut range = (i32::MAX, i32::MIN);
    for a in -128..128 {
        for b in -128..128 {
            let (x, z) = (a * 13, b * 15);
            let s = g.surface_at(x, z);
            let slot = match s.water.map(|w| w.0) {
                None => 0,
                Some(WaterBody::Ocean) => 1,
                Some(WaterBody::Lake) => 2,
                Some(WaterBody::River) => 3,
            };
            count[slot] += 1;
            range = (range.0.min(s.ground), range.1.max(s.ground));
            samples[slot].get_or_insert((x, z, s));
        }
    }
    eprintln!("sample heights {range:?}, dry/ocean/lake/river {count:?}");
    assert!(range.1 - range.0 > 220);
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("pack");
    for sample in samples {
        let (x, z, s) = sample.expect("missing water class");
        let (pos, local) = ChunkPos::from_world(IVec3::new(x, s.ground, z));
        let chunk = g.generate(pos);
        assert!(rules.blocks.0.state(chunk.get(local)).solid);
        // No solid terrain material should carry a cell appearance.
        assert_eq!(chunk.visuals().and_then(|v| v.at(local)), None);
        assert_eq!(g.surface_at(x, z), s);
        if let Some((kind, y)) = s.water {
            assert_eq!(g.0.water_column(x, z), Some((kind, s.ground + 1..=y)));
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            assert!(
                rules
                    .blocks
                    .0
                    .state(g.generate(pos).get(local))
                    .fluid
                    .is_some()
            );
        }
    }
}

/// Return the elevation range of a dry 32-by-32 building footprint.
fn dry_site(g: &Generator, x0: i32, z0: i32) -> Option<(i32, i32)> {
    let mut low = i32::MAX;
    let mut high = i32::MIN;
    for z in z0..z0 + 32 {
        for x in x0..x0 + 32 {
            let s = g.surface_at(x, z);
            if s.water.is_some() {
                return None;
            }
            low = low.min(s.ground);
            high = high.max(s.ground);
        }
    }
    Some((low, high))
}

/// Measure buildable land directly, since a Plains label alone says nothing about slope.
#[test]
fn regional_land_has_both_level_building_sites_and_rare_peaks() {
    let (mut dry, mut flat, mut peaks) = (0, 0, 0);
    for seed in [-1980697397, 20261128, 123456789] {
        let g = generator(seed);
        let sea = g.config().sea_level.unwrap();
        // Vary the offset in each region to avoid sampling one phase of the noise grid.
        for z in -5_i32..5 {
            for x in -5_i32..5 {
                let x0 = x * 1024 + (11 * x + 7 * z).rem_euclid(31) * 32;
                let z0 = z * 1024 + (3 * x - 13 * z).rem_euclid(31) * 32;
                let Some((low, high)) = dry_site(&g, x0, z0) else {
                    continue;
                };
                dry += 1;
                // Footprint flatness is a building-scale tolerance and does not scale.
                flat += i32::from(high - low <= 4);
                // Revision 14 scales heights above sea by k = 0.6: 260 * 0.6 = 156.
                peaks += i32::from(high - sea >= 156);
            }
        }
    }
    assert!(dry > 120, "only {dry} dry sites");
    assert!(flat * 5 >= dry, "{flat}/{dry} level sites");
    assert!(peaks > 0 && peaks * 8 < dry, "{peaks}/{dry} high sites");
}

/// Only bound geological states extend the original four habitat roles, even in a full registry.
#[test]
fn natural_ground_tracks_the_active_palette() {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap();
    let blocks = rules.blocks.0.as_ref();
    let id = |name: &str| blocks.state_by_name(name).expect(name);
    let g = Generator::from_settings(&rules.worldgen, blocks, None)
        .unwrap()
        .0;
    for rock in Rock::ALL {
        let key = rock.key();
        for form in ["raw", "gravel"] {
            assert!(g.is_natural_ground(id(&format!("{key}_{form}"))));
        }
        for form in ["bricks", "cobble"] {
            assert!(!g.is_natural_ground(id(&format!("{key}_{form}"))));
        }
        assert!(!g.is_natural_ground(id(&format!("loose_{key}"))));
    }
    for ore in &g.config().ores {
        let block = blocks.block(blocks.block_by_id(&ore.block).unwrap());
        for offset in 0..block.state_count {
            let state = BlockId(block.first_state.0 + offset);
            assert!(g.is_natural_ground(state), "{}", blocks.state_name(state));
        }
        if let Some(name) = &ore.nugget {
            let nugget =
                blocks.default_state(blocks.block_by_id(name).unwrap());
            assert!(!g.is_natural_ground(nugget));
        }
    }
    assert!(!g.is_natural_ground(BlockId::AIR));
    assert!(!g.is_natural_ground(BlockId(u16::MAX)));
    assert_eq!(g.erosion_cache_stats().builds, 0);

    // The same registry can back a pack without rocks or veins.
    let config = serde_json::from_str(include_str!(
        "../../voxel-worldgen/tests/fixtures/flat.json"
    ))
    .unwrap();
    let flat = Generator::from_config(config, blocks).unwrap().0;
    for name in ["grass", "dirt", "sand", "stone"] {
        assert!(flat.is_natural_ground(id(name)), "{name}");
    }
    for name in [
        "slate_raw",
        "granite_gravel",
        "ore_malachite",
        "veloren_grass",
    ] {
        assert!(!flat.is_natural_ground(id(name)), "{name}");
    }

    // Legacy role matching covered non-default variants. A loose alias still has no floor.
    let mut custom = flat.config().clone();
    custom.blocks.stone = "oak_log".parse().unwrap();
    custom.blocks.grass = "ground_malachite_nugget".parse().unwrap();
    let rebound = Generator::from_config(custom, blocks).unwrap().0;
    assert!(rebound.is_natural_ground(id("oak_log[axis=x]")));
    assert!(!rebound.is_natural_ground(id("ground_malachite_nugget")));
}

/// Check the building footprint as well as the player's floor and first view.
#[test]
fn regional_spawn_has_a_floor_and_clear_forward_view() {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("pack");
    for seed in [-1980697397, 20261128, 123456789] {
        let g = generator(seed);
        let feet = g.spawn_cell(&rules.blocks.0);
        // The resource survey should stay within the four regions around the origin.
        assert!(g.0.erosion_cache_stats().builds <= 4);
        let (low, high) =
            dry_site(&g, feet.x - 16, feet.z - 16).expect("dry spawn");
        assert!(high - low <= 4, "seed {seed}, spawn relief {low}..{high}");
        let read = |p| {
            let (chunk, local) = ChunkPos::from_world(p);
            g.generate(chunk).get(local)
        };
        // Inspect the final cells so a surface clue can neither support nor obstruct the body.
        let blocks = &rules.blocks.0;
        let floor = blocks.state(read(feet - IVec3::Y));
        assert!(floor.solid && floor.collision.contains(&Aabb::FULL));
        let body =
            PlayerMotion::body_at(feet.as_vec3() + Vec3::new(0.5, 0., 0.5));
        for cell in body.collision_cells() {
            let id = read(cell);
            assert_eq!(blocks.block_of(id).view_medium, ViewMedium::Air);
            assert!(
                blocks.state(id).collision.iter().all(|shape| {
                    !body.intersects(&shape.translated(cell.as_vec3()))
                }),
                "seed {seed}, blocked body at {cell:?}"
            );
        }
        for offset in 0..=4 {
            let eye = feet + IVec3::Y - IVec3::Z * offset;
            assert_eq!(
                read(eye),
                voxel_block::BlockId::AIR,
                "seed {seed}, obstructed at {eye:?}"
            );
        }
    }
}
