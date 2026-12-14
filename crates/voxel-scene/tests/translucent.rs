//! Camera movement, translucent mesh publication and index buffer reuse.

mod common;

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task},
};
use std::future::pending;
use voxel_chunk::ChunkPos;
use voxel_mesh::MeshBuffers;
use voxel_scene::{ChunkMeshes, MeshSeq, MeshTask, SortTask, TranslucentQuads};
use voxel_world::{
    ChunkCoord, ChunkMap, NeedsMesh, StreamingConfig, TaskOutcome,
};

/// Holds a real sort result until the test has moved the eye or edited the source quads.
#[derive(Component, Default)]
struct HeldSort(Option<Task<TaskOutcome<MeshBuffers>>>);

impl HeldSort {
    /// Keeps the sort in flight even when the worker finishes in the dispatch frame.
    fn hold(
        event: On<'_, '_, Add<SortTask>>,
        mut jobs: Query<'_, '_, (&mut Self, &mut SortTask)>,
    ) {
        if let Ok((mut held, mut sort)) = jobs.get_mut(event.entity) {
            held.0 = Some(std::mem::replace(
                &mut sort.task,
                AsyncComputeTaskPool::get().spawn(pending()),
            ));
        }
    }
}

/// Runs the world plugin with only the chunks supplied by the test.
fn sorting_app() -> App {
    let mut app = common::test_app(0);
    app.world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 0;
    app
}

/// Crosses a cell boundary and runs the game's normal dispatch and publication systems.
fn move_eye(app: &mut App, x: f32) {
    common::move_anchor(app, Vec3::X * x);
    app.update();
}

/// Moving before publication must respect the newest eye and reuse both CPU and mesh allocations.
#[test]
fn crossing_cells_reuses_buffers_and_only_publishes_the_latest_order() {
    let mut app = sorting_app();
    app.add_observer(HeldSort::hold);

    for narrow in [true, false] {
        // Each quad has a distinct vertex range and preserves its original AO diagonal.
        let indices: Vec<_> = (0..3)
            .flat_map(|q| [0, 1, 3, 1, 2, 3].map(|i| q * 4 + i))
            .collect();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_indices(if narrow {
            Indices::U16(indices.iter().map(|&i| i as u16).collect())
        } else {
            Indices::U32(indices.clone())
        });
        let world = app.world_mut();
        let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let child = world.spawn(Mesh3d(handle.clone())).id();
        let buffers = MeshBuffers::builder()
            .indices(indices)
            .quad_centers([1., 3., 5.].map(|x| Vec3::X * x).into())
            .build();
        let chunk = world
            .spawn((
                ChunkCoord(ChunkPos::default()),
                MeshSeq(1),
                ChunkMeshes::builder().translucent(Some(child)).build(),
                TranslucentQuads(buffers),
            ))
            .id();
        // The streamer registers every chunk; sorting finds its neighbors through the map.
        world
            .resource_mut::<ChunkMap>()
            .0
            .insert(ChunkPos::default(), chunk);
        let published = |w: &World| {
            let b = &w.get::<TranslucentQuads>(chunk).unwrap().0;
            (b.indices.as_ptr(), b.quad_centers.as_ptr())
        };
        let gpu_indices = |w: &World| {
            let mesh = w.resource::<Assets<Mesh>>().get(&handle).unwrap();
            match mesh.indices().unwrap() {
                Indices::U16(v) => v.as_ptr().cast::<()>(),
                Indices::U32(v) => v.as_ptr().cast::<()>(),
            }
        };
        let finish = |app: &mut App| {
            let mut entity = app.world_mut().entity_mut(chunk);
            if let Some(held) = entity.take::<HeldSort>() {
                entity.get_mut::<SortTask>().unwrap().task =
                    held.0.expect("dispatched worker");
            }
            assert!(
                common::run_until(app, 3000, |app| app
                    .world()
                    .get::<SortTask>(chunk)
                    .is_none()),
                "sort did not complete"
            );
        };
        let front = published(world);
        let asset = gpu_indices(world);
        move_eye(&mut app, 10.);
        assert!(app.world().get::<SortTask>(chunk).is_none());
        app.world_mut()
            .entity_mut(chunk)
            .insert(HeldSort::default());
        move_eye(&mut app, 0.);
        assert!(app.world().get::<SortTask>(chunk).is_some());
        // The worker can finish, but its result is not collected until after the player returns.
        move_eye(&mut app, 11.);
        finish(&mut app);
        assert_eq!(published(app.world()), front);
        let mut back = None;
        for (x, first_quad) in [(0., 2), (10., 0), (0., 2), (10., 0)] {
            move_eye(&mut app, x);
            finish(&mut app);
            if first_quad == 0 {
                assert_eq!(published(app.world()), front);
            } else {
                assert_eq!(
                    published(app.world()),
                    *back.get_or_insert_with(|| published(app.world()))
                );
            }
            let mesh =
                app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
            let first = mesh.indices().unwrap().iter().next();
            assert_eq!(first, Some(first_quad * 4));
            assert_eq!(gpu_indices(app.world()), asset);
        }
        // Neither endpoint order fits this intermediate eye; only the coalesced result may publish.
        app.world_mut()
            .entity_mut(chunk)
            .insert(HeldSort::default());
        move_eye(&mut app, 0.);
        move_eye(&mut app, 2.25);
        finish(&mut app);
        let centers = &app
            .world()
            .get::<TranslucentQuads>(chunk)
            .unwrap()
            .0
            .quad_centers;
        assert_eq!(centers.as_slice(), [Vec3::X * 5., Vec3::X, Vec3::X * 3.]);
        let mesh = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
        let indices: Vec<_> = mesh.indices().unwrap().iter().collect();
        assert_eq!(
            indices,
            [8, 9, 11, 9, 10, 11, 0, 1, 3, 1, 2, 3, 4, 5, 7, 5, 6, 7]
        );
        // A public component edit invalidates the in-flight buffer even without a generation change.
        app.world_mut()
            .entity_mut(chunk)
            .insert(HeldSort::default());
        move_eye(&mut app, 10.);
        assert!(app.world().get::<SortTask>(chunk).is_some());
        app.world_mut()
            .get_mut::<TranslucentQuads>(chunk)
            .unwrap()
            .0
            .quad_centers[0] = Vec3::X * 20.;
        finish(&mut app);
        assert_eq!(
            app.world()
                .get::<TranslucentQuads>(chunk)
                .unwrap()
                .0
                .quad_centers[0],
            Vec3::X * 20.
        );
        assert_eq!(
            app.world()
                .resource::<Assets<Mesh>>()
                .get(&handle)
                .unwrap()
                .indices()
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            indices
        );
        app.world_mut().despawn(chunk);
        app.world_mut().despawn(child);
    }
}

/// Crossing a cell while sortable geometry is being built must preserve both that job and real edits.
#[test]
fn movement_does_not_invalidate_a_pending_water_mesh() {
    let mut app = sorting_app();
    let world = app.world_mut();
    let child = world.spawn_empty().id();
    let chunk = world
        .spawn((
            ChunkCoord(ChunkPos::default()),
            MeshSeq(1),
            ChunkMeshes::builder().translucent(Some(child)).build(),
        ))
        .id();
    world
        .resource_mut::<ChunkMap>()
        .0
        .insert(ChunkPos::default(), chunk);
    app.update();
    assert!(app.world().entity(chunk).contains::<NeedsMesh>());

    // Hold the mesh job in flight over all three crossings.
    app.world_mut()
        .entity_mut(chunk)
        .remove::<NeedsMesh>()
        .insert(MeshTask {
            seq: 1,
            task: AsyncComputeTaskPool::get().spawn(pending()),
        });
    for x in [1., 2.] {
        move_eye(&mut app, x);
        assert!(
            !app.world().entity(chunk).contains::<NeedsMesh>(),
            "movement invalidated an in-flight water mesh"
        );
    }
    app.world_mut().entity_mut(chunk).insert(NeedsMesh);
    move_eye(&mut app, 3.);
    assert!(
        app.world().entity(chunk).contains::<NeedsMesh>(),
        "a block edit must still invalidate this result"
    );
}
