//! Block editing, remeshing and edit persistence.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::mesh::{Indices, VertexFormat};
use bevy::prelude::*;
use voxel_block::{Aabb, BlockId};
use voxel_chunk::ChunkPos;
use voxel_physics::SolidQuery;
use voxel_world::{
    ChunkData, ChunkMap, ChunkMeshes, EditError, MeshSeq, MeshTask, NeedsMesh,
    ReadVoxels, VoxelReader, VoxelWorld,
};

fn entity(app: &App, pos: IVec3) -> Option<Entity> {
    app.world()
        .resource::<ChunkMap>()
        .0
        .get(&ChunkPos(pos))
        .copied()
}

/// The chunk exists, has data and no mesh work pending.
fn settled(app: &mut App, pos: IVec3) -> bool {
    let Some(e) = entity(app, pos) else {
        return false;
    };
    let w = app.world();
    w.get::<ChunkData>(e).is_some()
        && w.get::<ChunkMeshes>(e).is_some()
        && w.get::<NeedsMesh>(e).is_none()
        && w.get::<MeshTask>(e).is_none()
}

fn settle(app: &mut App, chunks: &[IVec3]) {
    let ok = common::run_until(app, 5000, |app| {
        chunks.iter().all(|c| settled(app, *c))
    });
    assert!(ok, "chunks never settled");
}

fn set(app: &mut App, cell: IVec3, id: BlockId) -> Result<BlockId, EditError> {
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| w.set_block(cell, id))
        .expect("test setup")
}

fn get(app: &mut App, cell: IVec3) -> Option<BlockId> {
    app.world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.block(cell))
        .expect("test setup")
}

fn stone(app: &App) -> BlockId {
    let r = &app.world().resource::<voxel_assets::Blocks>().0;
    r.default_state(r.block_by_name("stone").expect("test setup"))
}

#[test]
fn chunks_get_mesh_children() {
    let mut app = common::test_app(2);
    settle(&mut app, &[IVec3::ZERO, IVec3::new(0, 1, 0)]);
    // Some chunk of the origin column holds the surface and draws it.
    let drawn = (-4..8).any(|y| {
        entity(&app, IVec3::new(0, y, 0))
            .and_then(|e| app.world().get::<ChunkMeshes>(e))
            .and_then(|m| m.solid)
            .is_some_and(|child| app.world().get::<Mesh3d>(child).is_some())
    });
    assert!(drawn);
    // Workers hand back meshes that are already compressed.
    let compressed = (-4..8).any(|y| {
        entity(&app, IVec3::new(0, y, 0))
            .and_then(|e| app.world().get::<ChunkMeshes>(e))
            .and_then(|m| m.solid)
            .and_then(|child| app.world().get::<Mesh3d>(child))
            .and_then(|m| app.world().resource::<Assets<Mesh>>().get(&m.0))
            .is_some_and(|mesh| {
                mesh.attributes().any(|(a, _)| {
                    a.id == Mesh::ATTRIBUTE_NORMAL.id
                        && a.format == VertexFormat::Snorm16x2
                })
            })
    });
    assert!(compressed);
}

#[test]
fn editing_border_cell_remeshes_neighbor() {
    let mut app = common::test_app(2);
    settle(&mut app, &[IVec3::ZERO, IVec3::NEG_X, IVec3::X]);
    let id = stone(&app);
    set(&mut app, IVec3::new(0, 5, 7), BlockId::AIR).expect("test setup");
    set(&mut app, IVec3::new(0, 6, 7), id).expect("test setup");
    for c in [IVec3::ZERO, IVec3::NEG_X] {
        let e = entity(&app, c).expect("test setup");
        assert!(app.world().get::<NeedsMesh>(e).is_some(), "{c}");
    }
    assert!(
        app.world()
            .get::<NeedsMesh>(entity(&app, IVec3::X).expect("test setup"))
            .is_none()
    );
}

#[test]
fn editing_corner_cell_marks_seven_neighbors() {
    let mut app = common::test_app(2);
    let around: Vec<IVec3> = (0..8)
        .map(|i| -IVec3::new(i & 1, (i >> 1) & 1, (i >> 2) & 1))
        .collect();
    settle(&mut app, &around);
    // Pick a value different from what is there so the edit is real.
    let id = if get(&mut app, IVec3::ZERO) == Some(BlockId::AIR) {
        stone(&app)
    } else {
        BlockId::AIR
    };
    set(&mut app, IVec3::ZERO, id).expect("test setup");
    for c in around {
        let e = entity(&app, c).expect("test setup");
        assert!(app.world().get::<NeedsMesh>(e).is_some(), "{c}");
    }
}

#[test]
fn consecutive_edits_converge_to_latest() {
    let mut app = common::test_app(2);
    settle(&mut app, &[IVec3::ZERO]);
    let e = entity(&app, IVec3::ZERO).expect("test setup");
    let before = app.world().get::<MeshSeq>(e).expect("test setup").0;
    let id = stone(&app);
    set(&mut app, IVec3::new(3, 3, 3), id).expect("test setup");
    app.update();
    set(&mut app, IVec3::new(4, 3, 3), id).expect("test setup");
    settle(&mut app, &[IVec3::ZERO]);
    assert!(app.world().get::<MeshSeq>(e).expect("test setup").0 > before);
    assert_eq!(get(&mut app, IVec3::new(4, 3, 3)), Some(id));
}

#[test]
fn edits_survive_unload_and_reload() {
    let mut app = common::test_app(1);
    settle(&mut app, &[IVec3::ZERO]);
    let cell = IVec3::new(5, 20, 5);
    // Write the opposite of what generation put there, so the edit is
    // real and a regenerated chunk would not match.
    let before = get(&mut app, cell).expect("loaded");
    let id = if before == BlockId::AIR {
        stone(&app)
    } else {
        BlockId::AIR
    };
    assert_eq!(set(&mut app, cell, id), Ok(before));
    common::move_anchor(&mut app, Vec3::new(5_000.0, 0.0, 0.0));
    assert!(common::run_until(&mut app, 3000, |app| entity(
        app,
        IVec3::ZERO
    )
    .is_none()));
    common::move_anchor(&mut app, Vec3::ZERO);
    settle(&mut app, &[IVec3::ZERO]);
    assert_eq!(get(&mut app, cell), Some(id));
}

#[test]
fn world_view_treats_unloaded_as_solid() {
    let mut app = common::test_app(1);
    app.update();
    let (far, above) = app
        .world_mut()
        .run_system_once(|r: VoxelReader<'_, '_>| {
            let view = r.view();
            (
                view.collision_boxes(IVec3::new(1_000_000, 0, 0)).to_vec(),
                view.collision_boxes(IVec3::new(0, 10_000, 0)).to_vec(),
            )
        })
        .expect("test setup");
    assert_eq!(far, vec![Aabb::FULL]);
    assert!(above.is_empty());
}

#[test]
fn editing_unloaded_cell_errors() {
    let mut app = common::test_app(1);
    app.update();
    let cell = IVec3::new(1_000_000, 0, 0);
    assert_eq!(
        set(&mut app, cell, BlockId::AIR),
        Err(EditError::NotLoaded(cell))
    );
    let high = IVec3::new(0, 10_000, 0);
    assert_eq!(
        set(&mut app, high, BlockId::AIR),
        Err(EditError::OutOfWorld(high))
    );
}

#[test]
fn stale_sort_never_overwrites_new_translucent_mesh() {
    use std::time::Duration;
    use voxel_mesh::MeshBuffers;
    use voxel_world::{SortTask, TaskOutcome, TranslucentQuads};

    let mut app = common::test_app(1);
    settle(&mut app, &[IVec3::ZERO]);
    let glass = {
        let r = &app.world().resource::<voxel_assets::Blocks>().0;
        r.default_state(r.block_by_name("glass").expect("glass"))
    };
    set(&mut app, IVec3::new(8, 31, 8), glass).expect("edit");
    settle(&mut app, &[IVec3::ZERO]);
    // A remesh is dispatched; a sort of the old quads starts meanwhile.
    set(&mut app, IVec3::new(9, 31, 8), glass).expect("edit");
    app.update();
    let e = entity(&app, IVec3::ZERO).expect("chunk");
    assert!(app.world().get::<MeshTask>(e).is_some(), "remesh in flight");
    let seq = app.world().get::<MeshSeq>(e).expect("seq").0;
    let task = TaskOutcome::spawn(tracing::Span::none(), || {
        std::thread::sleep(Duration::from_millis(300));
        MeshBuffers::builder().indices(vec![0, 0, 0]).build()
    });
    app.world_mut().entity_mut(e).insert(SortTask { seq, task });
    settle(&mut app, &[IVec3::ZERO]);
    common::run_until(&mut app, 600, |app| {
        app.world().get::<SortTask>(e).is_none()
    });
    let quads = app
        .world()
        .get::<TranslucentQuads>(e)
        .expect("quads")
        .0
        .indices
        .len();
    let child = app
        .world()
        .get::<ChunkMeshes>(e)
        .and_then(|m| m.translucent)
        .expect("child");
    let handle = app.world().get::<Mesh3d>(child).expect("mesh").0.clone();
    let mesh_indices = app
        .world()
        .resource::<Assets<Mesh>>()
        .get(&handle)
        .and_then(|m| m.indices())
        .map_or(0, |i| i.len());
    assert_eq!(mesh_indices, quads);
    assert_ne!(mesh_indices, 3, "stale sort result was applied");
}

#[test]
fn edits_at_negative_chunk_borders() {
    let mut app = common::test_app(2);
    let chunks = [IVec3::new(-1, 0, -1), IVec3::new(-2, 0, -1)];
    assert!(common::run_until(&mut app, 5000, |app| {
        chunks.iter().all(|c| {
            entity(app, *c)
                .is_some_and(|e| app.world().get::<ChunkData>(e).is_some())
        })
    }));
    let id = stone(&app);
    for cell in [IVec3::new(-33, 5, -1), IVec3::new(-32, 5, -1)] {
        let before = get(&mut app, cell).expect("loaded");
        let new = if before == BlockId::AIR {
            id
        } else {
            BlockId::AIR
        };
        assert_eq!(set(&mut app, cell, new), Ok(before));
        assert_eq!(get(&mut app, cell), Some(new));
        // Both sides of the x = -32 border remesh.
        for c in chunks {
            let e = entity(&app, c).expect("chunk");
            assert!(app.world().get::<NeedsMesh>(e).is_some(), "{cell} → {c}");
        }
        app.update();
    }
    // The edits landed in the chunks that own the cells.
    let owner = |app: &App, c: IVec3| {
        entity(app, c).is_some_and(|e| {
            app.world().get::<voxel_world::Edited>(e).is_some()
        })
    };
    assert!(
        owner(&app, IVec3::new(-2, 0, -1))
            && owner(&app, IVec3::new(-1, 0, -1))
    );
}

#[test]
fn translucent_faces_resort_when_camera_moves() {
    use voxel_world::{SortTask, TranslucentQuads};

    let mut app = common::test_app(1);
    // Chunk (0,3,0) spans y 96..128, open air above the terrain here.
    let sky = IVec3::new(0, 3, 0);
    settle(&mut app, &[sky]);
    let glass = {
        let r = &app.world().resource::<voxel_assets::Blocks>().0;
        r.default_state(r.block_by_name("glass").expect("glass"))
    };
    for x in [4, 12, 20] {
        set(&mut app, IVec3::new(x, 100, 8), glass).expect("edit");
    }
    settle(&mut app, &[sky]);
    let e = entity(&app, sky).expect("chunk");
    // Three chunks above the anchor is beyond the re-sort range: the
    // translucent mesh lives in the render world only.
    assert!(app.world().get::<TranslucentQuads>(e).is_none());
    for eye in [Vec3::new(30.5, 100.5, 8.5), Vec3::new(1.5, 100.5, 8.5)] {
        common::move_anchor(&mut app, eye);
        // Entering the range remeshes the chunk with a re-sortable copy.
        assert!(common::run_until(&mut app, 2000, |app| {
            app.update();
            let world = app.world();
            world.get::<SortTask>(e).is_none()
                && world.get::<NeedsMesh>(e).is_none()
                && world.get::<MeshTask>(e).is_none()
                && world.get::<TranslucentQuads>(e).is_some()
        }));
        let centers = &app
            .world()
            .get::<TranslucentQuads>(e)
            .expect("quads")
            .0
            .quad_centers;
        let local = eye - Vec3::new(0.0, 96.0, 0.0);
        let first = centers[0].distance_squared(local);
        assert!(
            centers
                .iter()
                .all(|c| c.distance_squared(local) <= first + 1e-3),
            "farthest first from {eye}"
        );
        // The re-sorted indices keep the mesh's narrow index width.
        let quads = centers.len();
        let child = app
            .world()
            .get::<ChunkMeshes>(e)
            .and_then(|m| m.translucent)
            .expect("translucent child");
        let handle = app.world().get::<Mesh3d>(child).expect("mesh").0.clone();
        let mesh = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(&handle)
            .expect("asset");
        assert!(
            matches!(mesh.indices(), Some(Indices::U16(i)) if i.len() == quads * 6),
            "indices widened or resized after re-sorting"
        );
    }
}

/// Camera fog follows the rendered waterline, including edits made while the eye is stationary.
#[test]
fn underwater_fog_tracks_each_eye_and_restores_its_air_settings() {
    use voxel_render::CameraEnvironment;

    let mut app = common::test_app(1);
    let cell = IVec3::new(0, 69, 0);
    settle(&mut app, &[ChunkPos::from_world(cell).0.0]);
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    let glass =
        registry.default_state(registry.block_by_name("glass").unwrap());
    set(&mut app, cell, water).unwrap();
    set(&mut app, cell + IVec3::Y, BlockId::AIR).unwrap();
    set(&mut app, cell + IVec3::X, glass).unwrap();

    let wet = GlobalTransform::from_xyz(0.5, 69.874, 0.5);
    let waterline = GlobalTransform::from_xyz(0.5, 69.875, 0.5);
    let air_color = Color::srgb(0.9, 0.3, 0.1);
    let air_fog = DistanceFog {
        color: air_color,
        falloff: FogFalloff::Exponential { density: 0.02 },
        ..default()
    };
    let first = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            CameraEnvironment::bundle(),
            wet,
            air_fog,
        ))
        .id();
    let second = app
        .world_mut()
        .spawn((Camera3d::default(), CameraEnvironment::bundle(), waterline))
        .id();
    // Crossing the waterline must never change the mesh pipeline key (presence of DistanceFog).
    let check = |app: &App, wet: [bool; 2]| {
        for (entity, submerged) in [first, second].into_iter().zip(wet) {
            assert_eq!(
                app.world()
                    .get::<CameraEnvironment>(entity)
                    .unwrap()
                    .underwater,
                submerged
            );
        }
        let fog = app.world().get::<DistanceFog>(first).unwrap();
        assert_eq!(fog.color, air_color);
        assert!(
            matches!(fog.falloff, FogFalloff::Exponential { density } if (density - 0.02).abs() < f32::EPSILON)
        );
        assert!(app.world().get::<DistanceFog>(second).is_none());
    };
    app.update();
    check(&app, [true, false]);
    app.world_mut().entity_mut(first).insert(waterline);
    app.update();
    check(&app, [false, false]);

    // Covering the cell fills its top two pixels for stationary eyes.
    set(&mut app, cell + IVec3::Y, water).unwrap();
    app.update();
    check(&app, [true, true]);
    set(&mut app, cell + IVec3::Y, BlockId::AIR).unwrap();
    app.world_mut()
        .entity_mut(second)
        .insert(GlobalTransform::from_xyz(1.5, 69.5, 0.5));
    app.update();
    check(&app, [false, false]);
}
