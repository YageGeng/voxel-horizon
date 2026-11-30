//! Chunk streaming around an anchor.

mod common;

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::{ChunkPos, LocalPos};
use voxel_world::{ChunkData, ChunkMap, GenTask};

fn column_ready(app: &mut App, x: i32, z: i32) -> bool {
    let world = app.world_mut();
    let map = world.resource::<ChunkMap>().0.clone();
    (ChunkPos::MIN_Y..ChunkPos::MAX_Y).all(|y| {
        map.get(&ChunkPos(IVec3::new(x, y, z)))
            .is_some_and(|e| world.get::<ChunkData>(*e).is_some())
    })
}

#[test]
fn chunks_around_anchor_become_ready() {
    let mut app = common::test_app(2);
    assert!(common::run_until(&mut app, 3000, |app| column_ready(
        app, 0, 0
    )));
}

#[test]
fn in_flight_never_exceeds_limit() {
    let mut app = common::test_app(3);
    for _ in 0..200 {
        app.update();
        let world = app.world_mut();
        let in_flight = world.query::<&GenTask>().iter(world).count();
        assert!(in_flight <= 4, "{in_flight}");
    }
}

#[test]
fn moving_anchor_far_unloads_old_chunks() {
    let mut app = common::test_app(1);
    assert!(common::run_until(&mut app, 3000, |app| column_ready(
        app, 0, 0
    )));
    common::move_anchor(&mut app, Vec3::new(10_000.0, 0.0, 0.0));
    let cleared = common::run_until(&mut app, 3000, |app| {
        let map = &app.world().resource::<ChunkMap>().0;
        map.keys().all(|p| p.0.x.abs() >= 100)
    });
    assert!(cleared);
    // Tasks of the old area are gone with their entities.
    let world = app.world_mut();
    assert!(world.query::<&GenTask>().iter(world).count() <= 4);
    assert!(common::run_until(&mut app, 3000, |app| column_ready(
        app, 312, 0
    )));
}

/// Regenerating both sides of a natural shoreline preserves the wet and dry parts of the seam.
#[test]
fn shoreline_survives_unloading_both_neighboring_chunks() {
    let mut app = common::test_app(1);
    // At this edge of the shipped seed, z=32 is underwater and z=37 is on land.
    let shore = Vec3::new(64.0, 52.0, 32.0);
    let chunks = [1, 2].map(|x| ChunkPos(IVec3::new(x, 1, 1)));
    let load = |app: &mut App| {
        common::move_anchor(app, shore);
        assert!(common::run_until(app, 3000, |app| {
            let world = app.world();
            let map = &world.resource::<ChunkMap>().0;
            chunks.iter().all(|pos| {
                map.get(pos)
                    .is_some_and(|id| world.get::<ChunkData>(*id).is_some())
            })
        }));
        let world = app.world();
        chunks.map(|pos| {
            let entity = world.resource::<ChunkMap>().0[&pos];
            Arc::clone(&world.get::<ChunkData>(entity).expect("shore data").0)
        })
    };
    let first = load(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    let water = registry
        .default_state(registry.block_by_name("water").expect("water block"));
    for (chunk, x) in first.iter().zip([31, 0]) {
        let cell = |y, z| chunk.get(LocalPos::new(x, y, z).expect("edge cell"));
        assert_eq!(cell(16, 0), water, "wet side at sea level");
        assert_eq!(cell(17, 0), BlockId::AIR, "air above the water");
        assert!(registry.state(cell(16, 5)).is_full_occluder(), "dry bank");
    }

    common::move_anchor(&mut app, Vec3::new(2048.0, 52.0, 32.0));
    assert!(common::run_until(&mut app, 3000, |app| {
        let map = &app.world().resource::<ChunkMap>().0;
        chunks.iter().all(|pos| !map.contains_key(pos))
    }));
    assert_eq!(first, load(&mut app));
}

#[test]
fn every_chunk_in_radius_gets_meshed() {
    let mut app = common::test_app(2);
    let done = common::run_until(&mut app, 5000, |app| {
        app.world()
            .resource::<voxel_world::StreamingStats>()
            .initial_done
    });
    assert!(done, "outer ring never meshed");
}

#[test]
fn world_floor_is_not_drawn() {
    let mut app = common::test_app(1);
    assert!(common::run_until(&mut app, 5000, |app| {
        app.world()
            .resource::<voxel_world::StreamingStats>()
            .initial_done
    }));
    let world = app.world_mut();
    let bottom = world.resource::<ChunkMap>().0
        [&ChunkPos(IVec3::new(0, ChunkPos::MIN_Y, 0))];
    let solid = world
        .get::<voxel_world::ChunkMeshes>(bottom)
        .and_then(|m| m.solid);
    let Some(child) = solid else { return };
    let handle = world.get::<Mesh3d>(child).expect("mesh").0.clone();
    let mesh = world
        .resource::<Assets<Mesh>>()
        .get(&handle)
        .expect("mesh asset");
    let positions = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|a| a.as_float3())
        .expect("positions");
    // Normals are compressed; a floor quad is the one whose four corners
    // all lie at y = 0 (side faces touch it with two corners only).
    let floor_faces = positions
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|quad| quad.iter().all(|p| p[1].abs() < 1e-3))
        .count();
    assert_eq!(floor_faces, 0);
}

#[test]
fn in_flight_default_matches_compute_pool() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let threads = bevy::tasks::AsyncComputeTaskPool::get().thread_num();
    assert_eq!(
        voxel_world::StreamingConfig::default().max_in_flight,
        threads * voxel_world::StreamingConfig::TASKS_PER_WORKER
    );
}

#[test]
fn meshing_stays_within_radius_and_in_flight_limit() {
    use voxel_world::{ChunkCoord, MeshTask};
    let mut app = common::test_app(2);
    for _ in 0..400 {
        app.update();
        let world = app.world_mut();
        let tasks: Vec<IVec3> = world
            .query_filtered::<&ChunkCoord, With<MeshTask>>()
            .iter(world)
            .map(|c| c.0.0)
            .collect();
        assert!(tasks.len() <= 4, "{} mesh tasks", tasks.len());
        // Radius 2 around the origin chunk: never mesh beyond it.
        assert!(
            tasks.iter().all(|p| p.x * p.x + p.z * p.z <= 4),
            "{tasks:?}"
        );
    }
}

#[test]
fn unload_scan_waits_for_anchor_to_move() {
    use voxel_world::{ChunkCoord, ChunkEntity};
    let mut app = common::test_app(1);
    assert!(common::run_until(&mut app, 3000, |app| column_ready(
        app, 0, 0
    )));
    // A stray chunk far away is left alone while the anchor stays put…
    let far = ChunkPos(IVec3::new(50, 0, 0));
    let e = app.world_mut().spawn((ChunkEntity, ChunkCoord(far))).id();
    app.world_mut().resource_mut::<ChunkMap>().0.insert(far, e);
    for _ in 0..10 {
        app.update();
    }
    assert!(app.world().resource::<ChunkMap>().0.contains_key(&far));
    // …and swept once the anchor enters another chunk.
    common::move_anchor(&mut app, Vec3::new(40.0, 0.0, 0.0));
    for _ in 0..3 {
        app.update();
    }
    assert!(!app.world().resource::<ChunkMap>().0.contains_key(&far));
}

#[test]
fn teleporting_keeps_tasks_bounded() {
    use voxel_world::MeshTask;
    let mut app = common::test_app(2);
    for step in 0..300 {
        if step % 30 == 0 {
            let x = (step / 30) as f32 * 2_000.0;
            common::move_anchor(&mut app, Vec3::new(x, 0.0, -x));
        }
        app.update();
        let world = app.world_mut();
        let generating = world.query::<&GenTask>().iter(world).count();
        let meshing = world.query::<&MeshTask>().iter(world).count();
        assert!(generating <= 4 && meshing <= 4, "{generating} / {meshing}");
    }
}

#[test]
fn default_radius_is_twelve() {
    assert_eq!(voxel_world::StreamingConfig::default().radius, 12);
}
