use glam::IVec3;
use voxel_worldgen::TerrainGenerator;

use super::common::{REFERENCE_SEED, World, name_of, registry, settings};

/// An inland plain can remain dry even when its entire surface is below sea level.
#[test]
fn inland_depressions_are_not_automatically_flooded() {
    let mut config = settings(REFERENCE_SEED);
    config.height_spline = vec![[-1., 42.], [1., 42.]];
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.habitats = None;
    config.loose = None;
    let registry = registry();
    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let mut world = World::from(&generator);
    assert!((-4..=4).any(|x| {
        let cell = IVec3::new(x * 64, 43, 0);
        name_of(&registry, world.block(cell)) == "air"
            && name_of(&registry, world.block(cell - IVec3::Y)) == "grass"
    }));
}

/// Sparse height queries and chunk filling share one cold watershed and remain stable after eviction.
#[test]
fn cold_queries_and_regeneration_match_parallel_chunks() {
    use std::{
        sync::{Arc, Barrier, mpsc},
        time::Duration,
    };
    use voxel_chunk::ChunkPos;
    let registry = registry();
    let mut config = settings(REFERENCE_SEED);
    config.tree_chance = 0.;
    let reference = TerrainGenerator::new(config.clone(), &registry).unwrap();
    let generator = Arc::new(TerrainGenerator::new(config, &registry).unwrap());
    let position = ChunkPos(IVec3::new(-29, 1, 9));
    let expected = reference.generate(position);
    let serial_builds = reference.watershed_cache_stats().builds;
    let gate = Arc::new(Barrier::new(6));
    let (tx, rx) = mpsc::channel();
    for i in 0..6 {
        let (g, gate, tx) =
            (Arc::clone(&generator), Arc::clone(&gate), tx.clone());
        std::thread::spawn(move || {
            gate.wait();
            if i % 2 == 0 {
                let _ = g.surface_height(-908, 306);
            }
            tx.send(g.generate(position))
                .expect("test receiver is alive");
        });
    }
    drop(tx);
    for _ in 0..6 {
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10))
                .expect("concurrent basin construction timed out"),
            expected
        );
    }
    assert_eq!(generator.watershed_cache_stats().builds, serial_builds);

    // Recycle all vertical-column and bank entries, then all basin plans on this very generator.
    for i in 0..1025 {
        let sky =
            ChunkPos(IVec3::new(32 + i % 33, ChunkPos::MAX_Y - 1, 32 + i / 33));
        let _ = generator.generate(sky);
    }
    for i in 0..40 {
        let _ = generator.water_at(i * 2048, 10);
    }
    let stats = generator.watershed_cache_stats();
    assert!(stats.entries <= 32 && stats.builds >= 40);
    assert_eq!(generator.generate(position), expected);
    assert!(generator.watershed_cache_stats().builds > stats.builds);
}

/// The natural bank of the upland river rises gently from the actual edge of its water.
#[test]
fn upland_river_has_walkable_banks() {
    use voxel_worldgen::WaterBody;
    let (g, _) = super::common::generator_with_seed(REFERENCE_SEED);
    let mut edges = 0;
    let mut highest = 0;
    for x in 5220..5420 {
        for z in 2640..2860 {
            let Some((WaterBody::River, level)) = g.water_at(x, z) else {
                continue;
            };
            for (dx, dz) in [(-1, 0), (1, 0), (0, 1), (0, -1)] {
                if g.water_at(x + dx, z + dz).is_none() {
                    let rise = g.surface_height(x + dx, z + dz) - level;
                    assert!(rise >= 0, "exposed water at {x}, {z}");
                    highest = highest.max(rise);
                    edges += 1;
                }
            }
        }
    }
    assert!(
        edges > 100,
        "expected an upland river, sampled {edges} banks"
    );
    assert!(
        highest <= 2,
        "highest dry bank is {highest} blocks above the adjacent water"
    );
}

/// A confluence and an elevated lake survive reversed horizontal and vertical generation order.
#[test]
fn watershed_chunks_match_in_reverse_order() {
    use voxel_chunk::ChunkPos;
    use voxel_worldgen::WaterBody;
    let (first, _) = super::common::generator_with_seed(REFERENCE_SEED);
    let (second, _) = super::common::generator_with_seed(REFERENCE_SEED);
    let sites = [
        (5329, 2801, WaterBody::River),
        (5364, 2738, WaterBody::Lake),
        (327, -2600, WaterBody::Ocean),
        (164, 197, WaterBody::River),
    ];
    let mut positions = Vec::new();
    for (x, z, kind) in sites {
        let (actual, level) =
            first.water_at(x, z).expect("documented wet landmark");
        assert_eq!(actual, kind);
        let pos = ChunkPos::from_world(IVec3::new(x, level, z)).0;
        for offset in [IVec3::ZERO, IVec3::Y, IVec3::X, IVec3::Z] {
            positions.push(ChunkPos(pos.0 + offset));
        }
    }
    let chunks: Vec<_> =
        positions.iter().map(|&pos| first.generate(pos)).collect();
    for (&pos, expected) in positions.iter().zip(&chunks).rev() {
        assert_eq!(second.generate(pos), *expected);
    }
}

/// Follows actual water faces from daylight through the descending rock passage and back into daylight.
#[test]
fn river_reemerges_downhill_with_a_stone_vault() {
    use std::collections::{HashSet, VecDeque};
    let (g, registry) = super::common::generator_with_seed(REFERENCE_SEED);
    let mut world = World::from(&g);
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    let inlet = IVec3::new(169, 60, 190);
    let outlet = IVec3::new(158, 53, 204);
    let throat = IVec3::new(164, 0, 197);
    let (_, wet) = g.water_column(throat.x, throat.z).unwrap();
    let level = *wet.end();
    let surface = g.surface_at(throat.x, throat.z);
    assert_eq!(
        surface.water,
        Some((voxel_worldgen::WaterBody::River, level))
    );
    assert!(surface.ground > level, "the rock roof is dry ground");
    for mouth in [inlet, outlet] {
        assert!(g.surface_height(mouth.x, mouth.z) < mouth.y);
        assert_eq!(world.block(mouth), water);
        assert_eq!(name_of(&registry, world.block(mouth + IVec3::Y)), "air");
    }
    for y in wet.clone() {
        assert_eq!(world.block(throat.with_y(y)), water);
    }
    assert_eq!(
        name_of(&registry, world.block(throat.with_y(wet.start() - 1))),
        "stone"
    );
    for y in level + 1..=level + 3 {
        assert_eq!(name_of(&registry, world.block(throat.with_y(y))), "air");
    }
    assert!(
        (level + 4..g.surface_height(throat.x, throat.z))
            .any(|y| name_of(&registry, world.block(throat.with_y(y)))
                == "stone")
    );
    let mut queue = VecDeque::from([inlet]);
    let mut seen = HashSet::from([inlet]);
    while let Some(p) = queue.pop_front() {
        for step in
            [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::NEG_Y]
        {
            let q = p + step;
            if (154..=171).contains(&q.x)
                && (189..=205).contains(&q.z)
                && q.y >= outlet.y
                && world.block(q) == water
                && seen.insert(q)
            {
                queue.push_back(q);
            }
        }
    }
    assert!(
        seen.contains(&outlet),
        "no downhill path between cave mouths"
    );
}

/// A dry stone ledge beside the river gives the gallery room beyond the wetted channel.
#[test]
fn river_cave_has_a_dry_rock_ledge() {
    let (g, reg) = super::common::generator_with_seed(REFERENCE_SEED);
    let mut world = World::from(&g);
    let mut ledges = 0;
    for x in 444..456 {
        for z in 344..356 {
            if g.water_at(x, z).is_some() || g.surface_height(x, z) < 49 {
                continue;
            }
            let at = |y| IVec3::new(x, y, z);
            if name_of(&reg, world.block(at(43))) == "stone"
                && (44..=46).all(|y| name_of(&reg, world.block(at(y))) == "air")
                && (47..=50)
                    .any(|y| name_of(&reg, world.block(at(y))) == "stone")
            {
                ledges += 1;
            }
        }
    }
    assert!(
        ledges >= 4,
        "expected a dry shelf under the rock vault, found {ledges} blocks"
    );
}
