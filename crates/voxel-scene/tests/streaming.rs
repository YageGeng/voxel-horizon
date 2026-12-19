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
    // Scale up regional detail to create a compact shore across the z=-384 seam.
    let mut config = app
        .world()
        .resource::<voxel_world::Generator>()
        .config()
        .clone();
    // Keep the shoreline within the reduced lowland detail amplitude.
    config.height_spline = vec![[-1., -0.06], [1., -0.06]];
    config.detail_frequency = 0.1;
    let g = voxel_world::Generator::from_config(
        config,
        &app.world().resource::<Blocks>().0,
    )
    .unwrap();
    app.insert_resource(g);
    let shore = Vec3::new(-349., 52., -384.);
    let chunks = [-13, -12].map(|z| ChunkPos(IVec3::new(-11, 1, z)));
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
    for (chunk, z) in first.iter().zip([31, 0]) {
        let cell = |x, y| chunk.get(LocalPos::new(x, y, z).expect("edge cell"));
        assert_eq!(cell(3, 16), water, "wet side at sea level");
        assert_eq!(cell(3, 17), BlockId::AIR, "air above the water");
        assert!(registry.state(cell(5, 16)).is_full_occluder(), "dry bank");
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
        .get::<voxel_scene::ChunkMeshes>(bottom)
        .and_then(|m| m.solid);
    let Some(child) = solid else { return };
    let handle = world.get::<Mesh3d>(child).expect("mesh").0.clone();
    let mesh = world
        .resource::<Assets<Mesh>>()
        .get(&handle)
        .expect("mesh asset");
    let vertices = common::decode_mesh(mesh).expect("packed vertices");
    // A floor quad is the one whose four corners all lie at y = 0
    // (side faces touch it with two corners only).
    let floor_faces = vertices
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|quad| quad.iter().all(|v| v.position.y.abs() < 1e-3))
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
    use voxel_scene::MeshTask;
    use voxel_world::ChunkCoord;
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
    use voxel_scene::MeshTask;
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

/// An expensive transparent stack spans multiple budgets and retains edits to already scanned rays.
#[test]
fn incremental_sky_scan_keeps_edits_between_frames() {
    use voxel_chunk::{Chunk, SkyBake, SkyHeights, SkyScan};
    let registry = common::registry();
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    let glass =
        registry.default_state(registry.block_by_name("glass").unwrap());
    let ray = LocalPos::new(0, 31, 0).unwrap();
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    chunk.set(LocalPos::new(31, 0, 31).unwrap(), glass);
    let mut bake = SkyBake::default();
    assert!(
        bake.advance(
            &SkyScan {
                layers: [&chunk; SkyScan::LAYERS],
                registry: &registry
            },
            &mut 384
        )
        .is_none()
    );
    chunk.set(ray, stone);
    let scan = SkyScan {
        layers: [&chunk; SkyScan::LAYERS],
        registry: &registry,
    };
    bake.refresh(ray, &scan);
    let mut budget = usize::MAX;
    let heights = bake.advance(&scan, &mut budget).unwrap();
    // The topmost repeated layer now reaches the higher Veloren ceiling.
    assert_eq!(heights.height(ray), ChunkPos::MAX_Y * Chunk::SIZE);
    // A clear column falls through to the world's floor.
    assert_eq!(
        heights.height(LocalPos::new(1, 0, 0).unwrap()),
        SkyHeights::BOTTOM
    );
}

/// Restoring nine complete glass stacks should unblock the anchor without hundreds of updates.
#[test]
fn restored_transparent_stacks_unblock_the_anchor_promptly() {
    use voxel_chunk::Chunk;
    use voxel_scene::ChunkMeshes;
    let mut app = common::test_app(0);
    let blocks = &app.world().resource::<Blocks>().0;
    let glass = blocks.default_state(blocks.block_by_name("glass").unwrap());
    let mut mixed = Chunk::Uniform(BlockId::AIR);
    mixed.set(LocalPos::new(31, 0, 31).unwrap(), glass);
    restore_anchor_neighborhood(&mut app, mixed);
    // Each column needs 393,216 interface checks, or twelve old frame quotas.
    assert!(common::run_until(&mut app, 80, |app| {
        let w = app.world_mut();
        w.query::<&ChunkMeshes>().iter(w).next().is_some()
    }));
}

/// Finishing empty cached chunks leaves the frame's swap slots available for drawable meshes.
#[test]
fn empty_results_do_not_consume_mesh_swaps() {
    use voxel_chunk::Chunk;
    use voxel_scene::{ChunkMeshes, MeshTask};
    use voxel_world::StreamingConfig;
    let mut app = common::test_app(0);
    // Hold publication until two real workers have finished, regardless of scheduler load.
    app.world_mut()
        .resource_mut::<StreamingConfig>()
        .mesh_swaps_per_frame = 0;
    restore_anchor_neighborhood(&mut app, Chunk::Uniform(BlockId::AIR));
    assert!(common::run_until(&mut app, 3000, |app| {
        let world = app.world_mut();
        world
            .query::<&MeshTask>()
            .iter(world)
            .filter(|t| t.task.is_finished())
            .nth(1)
            .is_some()
    }));
    app.world_mut()
        .resource_mut::<StreamingConfig>()
        .mesh_swaps_per_frame = 1;
    app.update();
    let world = app.world_mut();
    assert!(world.query::<&ChunkMeshes>().iter(world).count() >= 2);
}

/// Fills the restored anchor and its eight neighbors with the same immutable chunk data.
fn restore_anchor_neighborhood(app: &mut App, chunk: voxel_chunk::Chunk) {
    let chunk = Arc::new(chunk);
    let mut cache = app.world_mut().resource_mut::<voxel_world::EditedChunks>();
    for x in -1..=1 {
        for z in -1..=1 {
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                cache
                    .0
                    .insert(ChunkPos(IVec3::new(x, y, z)), Arc::clone(&chunk));
            }
        }
    }
}

/// Completed work releases its only worker slot before the next dispatch in the same update.
#[test]
fn finished_generation_refills_its_slot_in_the_same_frame() {
    use voxel_world::{ChunkCoord, StreamingConfig, TaskOutcome};
    let mut app = common::test_app(1);
    app.world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 1;
    // This fixture injects a real generation result, including its worker queue delay.
    let task = TaskOutcome::spawn_with_wait(tracing::Span::none(), || {
        (voxel_chunk::Chunk::Uniform(BlockId::AIR), Vec::new())
    });
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !task.is_finished() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let pos = ChunkPos::default();
    let entity = app.world_mut().spawn((ChunkCoord(pos), GenTask(task))).id();
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .insert(pos, entity);
    app.update();
    assert!(app.world().get::<ChunkData>(entity).is_some());
    assert!(app.world().resource::<ChunkMap>().0.len() > 1);
}

/// Radius changes update mesh visibility immediately and defer eviction until the anchor moves.
#[test]
fn radius_adjustment_keeps_distant_chunk_data_until_movement() {
    use voxel_scene::ChunkMeshes;
    use voxel_world::{ChunkCoord, StreamingConfig, StreamingStats};

    let mut app = common::test_app(12);
    app.world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 0;
    let positions = [ChunkPos(IVec3::X * 6), ChunkPos(IVec3::X * 10)];
    let entities = positions.map(|pos| {
        let world = app.world_mut();
        let entity = world
            .spawn((
                ChunkCoord(pos),
                ChunkMeshes::default(),
                Visibility::Inherited,
            ))
            .id();
        world.resource_mut::<ChunkMap>().0.insert(pos, entity);
        entity
    });
    let visibility = |app: &App| {
        entities.map(|id| app.world().get::<Visibility>(id).copied())
    };
    app.update();
    let queued = app.world().resource::<StreamingStats>().queued;
    let shown = Some(Visibility::Inherited);
    let hidden = Some(Visibility::Hidden);
    assert_eq!(visibility(&app), [shown, shown]);

    app.world_mut().resource_mut::<StreamingConfig>().radius = 4;
    app.update();
    assert!(app.world().resource::<StreamingStats>().queued < queued);
    assert_eq!(visibility(&app), [hidden, hidden]);

    app.world_mut().resource_mut::<StreamingConfig>().radius = 12;
    app.update();
    assert_eq!(visibility(&app), [shown, shown]);

    // The smaller data radius and unload margin still cover the nearer chunk after one step west.
    app.world_mut().resource_mut::<StreamingConfig>().radius = 4;
    app.world_mut()
        .resource_mut::<StreamingConfig>()
        .unload_margin = 3;
    app.update();
    common::move_anchor(&mut app, Vec3::NEG_X * 16.);
    app.update();
    assert_eq!(visibility(&app), [hidden, None]);
    assert!(
        !app.world()
            .resource::<ChunkMap>()
            .0
            .contains_key(&positions[1])
    );
}

/// Streamed baselines and revisioned edits drive the real sky and meshing pipeline headlessly.
#[test]
fn remote_baselines_and_boundary_edits_rebuild_visible_meshes() {
    use voxel_chunk::Chunk;
    use voxel_scene::ChunkMeshes;
    use voxel_world::{ChunkRevision, NeedsMesh, RemoteChunks, RemoteWorld};

    let mut app = common::test_app(1);
    app.insert_resource(RemoteWorld);
    let pos = ChunkPos::default();
    let neighbor = ChunkPos(IVec3::NEG_X);
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    let world = app.world_mut();
    for x in -1..=1 {
        for z in -1..=1 {
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                RemoteChunks(world).install_snapshot(
                    ChunkPos(IVec3::new(x, y, z)),
                    ChunkRevision(0),
                    Arc::clone(&air),
                );
            }
        }
    }
    let center = world.resource::<ChunkMap>().0[&pos];
    let west = world.resource::<ChunkMap>().0[&neighbor];
    let blocks = &world.resource::<Blocks>().0;
    let stone = blocks
        .default_state(blocks.block_by_name("stone").expect("fixture stone"));
    let edit = [(0, voxel_chunk::CellEdit::Set(stone))];
    world.entity_mut(west).remove::<NeedsMesh>();
    assert!(!RemoteChunks(world).apply_delta(
        pos,
        ChunkRevision(1),
        ChunkRevision(2),
        &edit
    ));
    assert!(RemoteChunks(world).apply_delta(
        pos,
        ChunkRevision(0),
        ChunkRevision(1),
        &edit
    ));
    assert!(world.get::<NeedsMesh>(west).is_some());
    assert!(common::run_until(&mut app, 3000, |app| app
        .world()
        .get::<ChunkMeshes>(center)
        .is_some_and(|mesh| mesh.solid.is_some())));
    let world = app.world_mut();
    assert_eq!(
        world.resource::<ChunkMap>().0.len(),
        9 * usize::try_from(ChunkPos::MAX_Y - ChunkPos::MIN_Y)
            .expect("positive layer count")
    );
    assert!(world.query::<&GenTask>().iter(world).next().is_none());
    RemoteChunks(world).unload(&[pos]);
    assert!(!world.resource::<ChunkMap>().0.contains_key(&pos));
    assert!(world.get_entity(center).is_err());
}
