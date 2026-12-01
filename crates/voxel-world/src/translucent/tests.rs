use super::*;
use crate::StreamingAnchor;
use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
};
use std::time::{Duration, Instant};

/// Moving before publication must respect the newest eye and reuse both CPU and mesh allocations.
#[test]
fn crossing_cells_reuses_buffers_and_only_publishes_the_latest_order() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .init_resource::<Assets<Mesh>>();
    let world = app.world_mut();
    let anchor = world
        .spawn((StreamingAnchor, GlobalTransform::default()))
        .id();
    let mut dispatch = Schedule::default();
    dispatch.add_systems(SortTask::start);
    let mut collect = Schedule::default();
    collect.add_systems(SortTask::apply);
    let move_eye = |world: &mut World, dispatch: &mut Schedule, x| {
        world
            .entity_mut(anchor)
            .insert(GlobalTransform::from_translation(Vec3::X * x));
        dispatch.run(world);
    };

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
                ChunkMeshes {
                    translucent: Some(child),
                    ..default()
                },
                TranslucentQuads(buffers),
            ))
            .id();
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
        let finish = |w: &mut World, collect: &mut Schedule| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while w.get::<SortTask>(chunk).is_some() {
                assert!(Instant::now() < deadline, "sort did not complete");
                collect.run(w);
                std::thread::yield_now();
            }
        };
        let front = published(world);
        let asset = gpu_indices(world);
        move_eye(world, &mut dispatch, 10.);
        assert!(world.get::<SortTask>(chunk).is_none());
        move_eye(world, &mut dispatch, 0.);
        assert!(world.get::<SortTask>(chunk).is_some());
        // The worker can finish, but its result is not collected until after the player returns.
        move_eye(world, &mut dispatch, 11.);
        finish(world, &mut collect);
        assert_eq!(published(world), front);
        let mut back = None;
        for (x, first_quad) in [(0., 2), (10., 0), (0., 2), (10., 0)] {
            move_eye(world, &mut dispatch, x);
            finish(world, &mut collect);
            if first_quad == 0 {
                assert_eq!(published(world), front);
            } else {
                assert_eq!(
                    published(world),
                    *back.get_or_insert_with(|| published(world))
                );
            }
            let mesh = world.resource::<Assets<Mesh>>().get(&handle).unwrap();
            let first = mesh.indices().unwrap().iter().next();
            assert_eq!(first, Some(first_quad * 4));
            assert_eq!(gpu_indices(world), asset);
        }
        // Neither endpoint order fits this intermediate eye; only the coalesced result may publish.
        move_eye(world, &mut dispatch, 0.);
        move_eye(world, &mut dispatch, 2.25);
        finish(world, &mut collect);
        let centers =
            &world.get::<TranslucentQuads>(chunk).unwrap().0.quad_centers;
        assert_eq!(centers.as_slice(), [Vec3::X * 5., Vec3::X, Vec3::X * 3.]);
        let mesh = world.resource::<Assets<Mesh>>().get(&handle).unwrap();
        let indices: Vec<_> = mesh.indices().unwrap().iter().collect();
        assert_eq!(
            indices,
            [8, 9, 11, 9, 10, 11, 0, 1, 3, 1, 2, 3, 4, 5, 7, 5, 6, 7]
        );
        // A public component edit invalidates the in-flight buffer even without a generation change.
        move_eye(world, &mut dispatch, 10.);
        assert!(world.get::<SortTask>(chunk).is_some());
        world
            .get_mut::<TranslucentQuads>(chunk)
            .unwrap()
            .0
            .quad_centers[0] = Vec3::X * 20.;
        finish(world, &mut collect);
        assert_eq!(
            world.get::<TranslucentQuads>(chunk).unwrap().0.quad_centers[0],
            Vec3::X * 20.
        );
        assert_eq!(
            world
                .resource::<Assets<Mesh>>()
                .get(&handle)
                .unwrap()
                .indices()
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            indices
        );
        world.despawn(chunk);
        world.despawn(child);
    }
}
