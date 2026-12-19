//! Block editing, remeshing and edit persistence.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::mesh::{Indices, VertexFormat};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use voxel_block::{Aabb, BlockId};
use voxel_chunk::ChunkPos;
use voxel_physics::SolidQuery;
use voxel_scene::{ChunkMeshes, MeshSeq, MeshTask};
use voxel_world::{
    ChunkData, ChunkMap, DroppedItem, EditError, NeedsMesh, ReadVoxels,
    VoxelReader, VoxelWorld,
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

/// A plant needs a sturdy top below it: it cannot be placed over air or a bottom slab, and
/// removing its ground breaks it into one dropped item.
#[test]
fn plants_stand_on_sturdy_tops_and_break_with_them() {
    let mut app = common::test_app(1);
    settle(&mut app, &[IVec3::new(0, 1, 0)]);
    let state = |app: &App, name: &str| {
        let r = &app.world().resource::<voxel_assets::Blocks>().0;
        r.default_state(r.block_by_name(name).expect("fixture block"))
    };
    let (poppy, slab) = (state(&app, "poppy"), state(&app, "slab"));
    let stone = stone(&app);
    let ground = IVec3::new(3, 40, 5);
    let cell = ground + IVec3::Y;
    set(&mut app, cell, BlockId::AIR).expect("clear the plant cell");
    set(&mut app, ground, BlockId::AIR).expect("clear the ground");
    assert_eq!(
        set(&mut app, cell, poppy),
        Err(EditError::Unsupported(cell))
    );
    set(&mut app, ground, slab).expect("bottom slab");
    assert_eq!(
        set(&mut app, cell, poppy),
        Err(EditError::Unsupported(cell))
    );
    set(&mut app, ground, stone).expect("full block");
    set(&mut app, cell, poppy).expect("the plant stands on stone");
    set(&mut app, ground, BlockId::AIR).expect("mine the ground");
    assert_eq!(get(&mut app, cell), Some(BlockId::AIR));
    let item = common::item(&app, "poppy");
    let world = app.world_mut();
    let drops: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .filter(|drop| drop.stack().item == item)
        .map(|drop| drop.position().floor().as_ivec3())
        .collect();
    assert_eq!(drops, [cell]);
}

/// A torch stands on a full block but not on a bottom slab, hangs only on a wall's whole
/// side, and drops once the block holding it is mined.
#[test]
fn torches_hang_on_sturdy_faces_and_drop_without_them() {
    let mut app = common::test_app(1);
    settle(&mut app, &[IVec3::new(0, 1, 0)]);
    let registry = app.world().resource::<voxel_assets::Blocks>().0.clone();
    let named = |name: &str| {
        registry.default_state(registry.block_by_name(name).expect("fixture"))
    };
    let (standing, slab, stone) =
        (named("torch"), named("slab"), named("stone"));
    let wall = registry
        .with_property(standing, "facing", "east")
        .expect("wall torch");
    // The holder, a torch on top of it, and one hung on its east side over open air.
    let holder = IVec3::new(3, 40, 5);
    let (top, side) = (holder + IVec3::Y, holder + IVec3::X);
    for cell in [top, side, side - IVec3::Y, holder] {
        set(&mut app, cell, BlockId::AIR).expect("clear the scene");
    }
    assert_eq!(set(&mut app, side, wall), Err(EditError::Unsupported(side)));
    set(&mut app, holder, slab).expect("bottom slab");
    assert_eq!(
        set(&mut app, top, standing),
        Err(EditError::Unsupported(top))
    );
    assert_eq!(set(&mut app, side, wall), Err(EditError::Unsupported(side)));
    set(&mut app, holder, stone).expect("full block");
    set(&mut app, top, standing).expect("the torch stands on stone");
    set(&mut app, side, wall).expect("the torch hangs on stone");
    set(&mut app, holder, BlockId::AIR).expect("mine the holder");
    assert_eq!(
        [get(&mut app, top), get(&mut app, side)],
        [Some(BlockId::AIR); 2]
    );
    let item = common::item(&app, "torch");
    let world = app.world_mut();
    let mut drops: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .filter(|drop| drop.stack().item == item)
        .map(|drop| drop.position().floor().as_ivec3())
        .collect();
    drops.sort_by_key(|cell| cell.to_array());
    let mut expected = [top, side];
    expected.sort_by_key(|cell| cell.to_array());
    assert_eq!(drops, expected);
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
    // Workers hand back meshes that are already packed.
    let compressed = (-4..8).any(|y| {
        entity(&app, IVec3::new(0, y, 0))
            .and_then(|e| app.world().get::<ChunkMeshes>(e))
            .and_then(|m| m.solid)
            .and_then(|child| app.world().get::<Mesh3d>(child))
            .and_then(|m| app.world().resource::<Assets<Mesh>>().get(&m.0))
            .is_some_and(|mesh| {
                mesh.attributes().any(|(a, _)| {
                    a.id == voxel_render::PACKED_VERTEX.id
                        && a.format == VertexFormat::Uint32x4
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

/// Workers reconstruct the same cross-chunk receiver after both edited snapshots unload and return.
#[test]
fn streamed_receiver_recovers_light_after_reload_and_removal() {
    let mut app = common::test_app(2);
    let receiver = IVec3::new(33, 208, 16);
    let source = IVec3::new(27, 208, 16);
    let neighbors = [
        ChunkPos::from_world(source).0.0,
        ChunkPos::from_world(receiver).0.0,
    ];
    settle(&mut app, &neighbors);
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    let lamp =
        registry.default_state(registry.block_by_name("lamp").expect("lamp"));
    let wall = stone(&app);
    set(&mut app, receiver, wall).expect("place receiver in empty sky");
    set(&mut app, source, lamp).expect("place emitter across seam");
    let brightest_face = |app: &App| {
        let world = app.world();
        let chunk = entity(app, neighbors[1]).expect("receiver chunk");
        let child = world
            .get::<ChunkMeshes>(chunk)
            .and_then(|m| m.solid)
            .expect("drawn receiver");
        let handle = &world.get::<Mesh3d>(child).expect("mesh handle").0;
        let mesh = world
            .resource::<Assets<Mesh>>()
            .get(handle)
            .expect("built mesh");
        common::decode_mesh(mesh)
            .expect("packed light attribute")
            .iter()
            .map(|v| i32::from((v.light >> 2) & 15))
            .max()
            .unwrap()
    };
    settle(&mut app, &neighbors);
    assert_eq!(brightest_face(&app), 10);
    common::move_anchor(&mut app, Vec3::X * 5_000.0);
    assert!(common::run_until(&mut app, 3000, |app| neighbors
        .iter()
        .all(|p| entity(app, *p).is_none())));
    common::move_anchor(&mut app, Vec3::ZERO);
    settle(&mut app, &neighbors);
    assert_eq!(brightest_face(&app), 10);
    set(&mut app, source, BlockId::AIR).expect("remove reloaded emitter");
    settle(&mut app, &neighbors);
    assert_eq!(brightest_face(&app), 0);
}

/// A wall outside a lamp's remaining range must leave the next chunk's mesh alone.
#[test]
fn distant_lamp_does_not_dirty_adjacent_mesh() {
    let mut app = common::test_app(2);
    let center = IVec3::new(0, 6, 0);
    let neighbors = [center, center + IVec3::X];
    settle(&mut app, &neighbors);
    let r = &app.world().resource::<voxel_assets::Blocks>().0;
    let lamp = r.default_state(r.block_by_name("lamp").unwrap());
    let wall = stone(&app);
    let source = IVec3::new(1, 208, 16);
    // The second edit is barely lit, but the light cannot reach the receiving mesh via that cell.
    for (source_x, x) in [(1, 30), (14, 26)] {
        set(&mut app, source.with_x(source_x), lamp).unwrap();
        settle(&mut app, &neighbors);
        set(&mut app, IVec3::new(x, 208, 16), wall).unwrap();
        let e = entity(&app, neighbors[1]).unwrap();
        assert!(app.world().get::<NeedsMesh>(e).is_none(), "edit at x={x}");
    }
}

/// An edited sky chunk can return to a four-bit palette when it enters the unload cache.
#[test]
fn unload_compacts_an_edited_wide_palette() {
    let mut app = common::test_app(1);
    let pos = ChunkPos(IVec3::new(0, 6, 0));
    settle(&mut app, &[pos.0]);
    // Raw state IDs are permitted by the edit API; unknown IDs resolve to air in the registry.
    // Sixteen other states plus air require byte indices. Keep one edit when thinning the row.
    let registry = std::sync::Arc::clone(
        &app.world().resource::<voxel_assets::Blocks>().0,
    );
    let states = (1..)
        .map(BlockId)
        .filter(|&id| !registry.needs_support(id))
        .take(16);
    for (x, state) in (1..).zip(states) {
        set(&mut app, pos.origin() + IVec3::X * x, state).unwrap();
    }
    let kept = get(&mut app, pos.origin() + IVec3::X).unwrap();
    for x in 2..=16 {
        set(&mut app, pos.origin() + IVec3::X * x, BlockId::AIR).unwrap();
    }
    let loaded = app
        .world()
        .get::<ChunkData>(entity(&app, pos.0).unwrap())
        .unwrap();
    assert!(loaded.0.may_compact_for_cache());
    common::move_anchor(&mut app, Vec3::X * 5000.);
    assert!(
        common::run_until(&mut app, 3000, |app| entity(app, pos.0).is_none())
    );
    assert!(common::run_until(&mut app, 10, |app| {
        let chunk =
            &app.world().resource::<voxel_world::EditedChunks>().0[&pos];
        !chunk.may_compact_for_cache()
            && chunk.get(ChunkPos::from_world(pos.origin() + IVec3::X).1)
                == kept
    }));
}

/// Interior source and wall edits remesh receivers across the seam, including on removal.
#[test]
fn light_edits_remesh_reachable_neighbors() {
    let mut app = common::test_app(2);
    let near = [IVec3::ZERO, IVec3::X, IVec3::NEG_X];
    settle(&mut app, &near);
    let r = &app.world().resource::<voxel_assets::Blocks>().0;
    let lamp = r.default_state(r.block_by_name("lamp").expect("lamp"));
    let slab = r.default_state(r.block_by_name("slab").unwrap());
    let wall = stone(&app);
    let source = IVec3::new(27, 16, 16);
    let shutter = source + IVec3::X;
    for (at, id) in [(source, BlockId::AIR), (shutter, BlockId::AIR)] {
        set(&mut app, at, id).expect("prepare tunnel");
    }
    settle(&mut app, &near);
    for (at, id, lights_neighbor) in [
        (source, lamp, true),
        // Only the sealed bottom changes between air and a bottom slab.
        (shutter, slab, true),
        (shutter, BlockId::AIR, true),
        (shutter, wall, true),
        (shutter, BlockId::AIR, true),
        (source, BlockId::AIR, true),
        (shutter, wall, false),
    ] {
        set(&mut app, at, id).expect("edit loaded chunk");
        for (pos, dirty) in [(IVec3::X, lights_neighbor), (IVec3::NEG_X, false)]
        {
            let e = entity(&app, pos).expect("loaded neighbor");
            assert_eq!(
                app.world().get::<NeedsMesh>(e).is_some(),
                dirty,
                "{at} {id:?} -> {pos}"
            );
        }
        settle(&mut app, &near);
    }
}

#[test]
fn editing_corner_cell_marks_seven_neighbors() {
    let mut app = common::test_app(2);
    // The lowest corner of chunk row 1, so all seven neighbors lie inside the world.
    let corner = IVec3::new(0, voxel_chunk::Chunk::SIZE, 0);
    let around: Vec<IVec3> = (0..8)
        .map(|i| IVec3::Y - IVec3::new(i & 1, (i >> 1) & 1, (i >> 2) & 1))
        .collect();
    settle(&mut app, &around);
    // Pick a value different from what is there so the edit is real.
    let id = if get(&mut app, corner) == Some(BlockId::AIR) {
        stone(&app)
    } else {
        BlockId::AIR
    };
    set(&mut app, corner, id).expect("test setup");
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
    // Both cells are solid deep rock in the regional flat profile.
    let id = BlockId::AIR;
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
    use voxel_scene::{SortTask, TranslucentQuads};
    use voxel_world::TaskOutcome;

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
    let e = entity(&app, IVec3::ZERO).expect("chunk");
    // Neighboring chunks may still occupy the pool; inject the stale sort once this remesh starts.
    assert!(
        common::run_until(&mut app, 600, |app| app
            .world()
            .get::<MeshTask>(e)
            .is_some()),
        "remesh in flight"
    );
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
    use voxel_scene::{SortTask, TranslucentQuads};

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

    // A source stands 8/9 of a cell high, like vanilla water.
    let wet = GlobalTransform::from_xyz(0.5, 69.888, 0.5);
    let waterline = GlobalTransform::from_xyz(0.5, 69.889, 0.5);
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

    // Covering the cell fills the gap above its waterline for stationary eyes.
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

/// Reads the two independent light channels from the packed top face under a tunnel cell.
fn floor_light(app: &App, air: IVec3) -> Option<(i32, i32)> {
    let (pos, local) = ChunkPos::from_world(air - IVec3::Y);
    let world = app.world();
    let chunk = entity(app, pos.0)?;
    let child = world.get::<ChunkMeshes>(chunk)?.solid?;
    let handle = &world.get::<Mesh3d>(child)?.0;
    let mesh = world.resource::<Assets<Mesh>>().get(handle)?;
    let vertices = common::decode_mesh(mesh)?;
    let point = local.as_ivec3().as_vec3() + Vec3::new(0.5, 1.0, 0.5);
    for quad @ [first, ..] in vertices.as_chunks::<4>().0 {
        let corners = quad.iter().map(|v| v.position);
        let min = corners.clone().fold(Vec3::splat(f32::INFINITY), Vec3::min);
        let max = corners.fold(Vec3::splat(f32::NEG_INFINITY), Vec3::max);
        if (min.y - max.y).abs() < f32::EPSILON
            && point.cmpge(min).all()
            && point.cmple(max).all()
        {
            let light = i32::from(first.light >> 2);
            return Some((15 - (light >> 4), light & 15));
        }
    }
    None
}

/// A distant cap controls daylight down a three-chunk shaft and across a horizontal chunk seam.
#[test]
fn skylight_tracks_a_distant_roof_and_decays_into_a_tunnel() {
    use std::sync::Arc;
    use voxel_chunk::Chunk;
    use voxel_world::EditedChunks;
    let mut app = common::test_app(1);
    let rock = stone(&app);
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    let lamp = registry.default_state(registry.block_by_name("lamp").unwrap());
    let glass =
        registry.default_state(registry.block_by_name("glass").unwrap());
    let slab = registry.default_state(registry.block_by_name("slab").unwrap());
    let mut cached = EditedChunks::default();
    let entrance = IVec3::new(30, 168, 16);
    for x in 0..=1 {
        for y in 5..=7 {
            let pos = ChunkPos(IVec3::new(x, y, 0));
            cached.0.insert(
                pos,
                Arc::new(Chunk::from_fn(|local| {
                    let p = pos.origin() + local.as_ivec3();
                    if p.z == entrance.z
                        && ((p.x == entrance.x && p.y >= entrance.y)
                            || (p.y == entrance.y && (30..=48).contains(&p.x)))
                    {
                        BlockId::AIR
                    } else {
                        rock
                    }
                })),
            );
        }
    }
    app.insert_resource(cached);
    common::move_anchor(&mut app, entrance.as_vec3());
    let chunks = [
        IVec3::new(0, 5, 0),
        IVec3::new(1, 5, 0),
        IVec3::new(0, 7, 0),
    ];
    settle(&mut app, &chunks);
    let cap = entrance.with_y(248);
    let levels = |app: &App| {
        [0, 1, 2, 8, 14, 15].map(|d| {
            floor_light(app, entrance + IVec3::X * d)
                .expect("visible tunnel floor")
                .0
        })
    };
    assert_eq!(levels(&app), [15, 14, 13, 7, 1, 0]);
    // Both sides of the shutter are already under the roof; only scattered light changes here.
    set(&mut app, entrance + IVec3::X, rock).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(
        floor_light(&app, entrance + IVec3::X * 2)
            .expect("floor behind shutter")
            .0,
        0
    );
    set(&mut app, entrance + IVec3::X, BlockId::AIR).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(levels(&app), [15, 14, 13, 7, 1, 0]);
    set(&mut app, cap, rock).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(levels(&app), [0; 6]);
    set(&mut app, entrance + IVec3::X * 4, lamp).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(floor_light(&app, entrance + IVec3::X * 6), Some((0, 13)));
    common::move_anchor(&mut app, Vec3::X * 5000.);
    assert!(common::run_until(&mut app, 3000, |app| chunks
        .iter()
        .all(|p| entity(app, *p).is_none())));
    // Return from the eastern upper chunk so generation priorities reverse.
    common::move_anchor(&mut app, (cap + IVec3::X * 4).as_vec3());
    settle(&mut app, &chunks);
    assert_eq!(floor_light(&app, entrance + IVec3::X * 6), Some((0, 13)));
    set(&mut app, entrance + IVec3::X * 4, BlockId::AIR).unwrap();
    set(&mut app, cap, glass).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(levels(&app), [15, 14, 13, 7, 1, 0]);
    // The bottom of this slab closes the interface between two vertical chunks.
    let seam = cap.with_y(224);
    set(&mut app, seam, slab).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(levels(&app), [0; 6]);
    set(&mut app, seam, BlockId::AIR).unwrap();
    settle(&mut app, &chunks);
    assert_eq!(levels(&app), [15, 14, 13, 7, 1, 0]);
}

/// Editing an in-flight mesh queues its successor before the stale result is collected.
#[test]
fn mesh_backlog_counts_the_replacement_for_a_running_job() {
    use voxel_scene::StreamingQueues;
    let mut app = common::test_app(0);
    let column: Vec<_> = (ChunkPos::MIN_Y..ChunkPos::MAX_Y)
        .map(|y| IVec3::new(0, y, 0))
        .collect();
    settle(&mut app, &column);
    let glass = {
        let registry = &app.world().resource::<voxel_assets::Blocks>().0;
        registry.default_state(
            registry.block_by_name("glass").expect("glass block"),
        )
    };
    set(&mut app, IVec3::new(5, 6, 8), glass).expect("first edit");
    let chunk = entity(&app, IVec3::ZERO).expect("loaded chunk");
    assert!(common::run_until(&mut app, 600, |app| app
        .world()
        .get::<MeshTask>(chunk)
        .is_some()));
    let queues = |app: &mut App| {
        app.world_mut()
            .run_system_once(|queues: StreamingQueues<'_, '_>| queues.mesh())
            .expect("queue snapshot")
    };
    assert_eq!(queues(&mut app), (0, 1));
    set(&mut app, IVec3::new(6, 6, 8), glass).expect("second edit");
    assert_eq!(queues(&mut app), (1, 1));
    settle(&mut app, &column);
    assert_eq!(queues(&mut app), (0, 0));
}

/// Placed water spreads on its scheduled fluid tick through ordinary world edits.
#[test]
fn placed_water_spreads_on_its_fluid_tick() {
    let mut app = common::test_app(1);
    settle(&mut app, &[IVec3::ZERO]);
    let stone = stone(&app);
    let registry = std::sync::Arc::clone(
        &app.world().resource::<voxel_assets::Blocks>().0,
    );
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    // A walled-off stone floor keeps generated terrain out of the flow.
    for x in 3..=13 {
        for z in 3..=13 {
            set(&mut app, IVec3::new(x, 19, z), stone).unwrap();
            set(&mut app, IVec3::new(x, 20, z), BlockId::AIR).unwrap();
        }
    }
    let source = IVec3::new(8, 20, 8);
    set(&mut app, source, water).unwrap();
    // A quarter second becomes due on the eighth 30 Hz step. Advance
    // one tick at a time so Bevy never clamps an entire wave to 250 ms.
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        voxel_core::DayTime::TICK,
    ));
    let level = |n: u8| {
        registry
            .with_property(water, "level", &n.to_string())
            .unwrap()
    };
    let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
    for _ in 0..8 {
        app.update();
    }
    for side in sides {
        assert_eq!(get(&mut app, source + side), Some(level(1)), "{side}");
        assert_eq!(get(&mut app, source + side * 2), Some(BlockId::AIR));
    }
    // The cells written by that tick were scheduled for the next delay.
    for _ in 0..8 {
        app.update();
    }
    for side in sides {
        assert_eq!(get(&mut app, source + side * 2), Some(level(2)), "{side}");
    }
}
