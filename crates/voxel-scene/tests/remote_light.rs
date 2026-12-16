//! Cross-chunk block light as published by real mesh workers, without a renderer.

mod common;

use std::sync::Arc;

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::{CellEdit, Chunk, ChunkPos, LocalPos};
use voxel_scene::{ChunkMeshes, MeshTask};
use voxel_world::{
    ChunkData, ChunkMap, ChunkRevision, EditedChunks, NeedsMesh, RemoteChunks,
    RemoteWorld, VoxelWorld,
};

/// A sealed tunnel keeps daylight from incidentally invalidating the receiver.
struct Tunnel {
    app: App,
    stone: BlockId,
    lamp: BlockId,
}

impl Tunnel {
    const SOURCE: IVec3 = IVec3::new(27, 16, 16);
    const RECEIVER: ChunkPos = ChunkPos(IVec3::X);

    /// Carve only x=28..32, leaving a solid source cell and a wall at x=33.
    fn new() -> Self {
        let mut app = common::test_app(1);
        let registry = &app.world().resource::<Blocks>().0;
        let stone = registry.state_by_name("stone").expect("fixture stone");
        let lamp = registry.state_by_name("lamp").expect("fixture lamp");
        let mut cached = EditedChunks::default();
        for pos in [ChunkPos::default(), Self::RECEIVER] {
            let mut chunk = Chunk::Uniform(stone);
            for x in 28..=32 {
                let (owner, local) =
                    ChunkPos::from_world(Self::SOURCE.with_x(x));
                if owner == pos {
                    chunk.set(local, BlockId::AIR);
                }
            }
            cached.0.insert(pos, Arc::new(chunk));
        }
        app.insert_resource(cached);
        let mut tunnel = Self { app, stone, lamp };
        assert_eq!(tunnel.light(), 0);
        tunnel
    }

    /// Wait for both meshes and sample the west face of the receiver wall itself.
    fn light(&mut self) -> u16 {
        assert!(common::run_until(&mut self.app, 5000, |app| {
            let world = app.world();
            let map = &world.resource::<ChunkMap>().0;
            [ChunkPos::default(), Self::RECEIVER].iter().all(|pos| {
                map.get(pos).is_some_and(|&e| {
                    world.get::<ChunkMeshes>(e).is_some()
                        && world.get::<NeedsMesh>(e).is_none()
                        && world.get::<MeshTask>(e).is_none()
                })
            })
        }));
        let world = self.app.world();
        let receiver = *world
            .resource::<ChunkMap>()
            .0
            .get(&Self::RECEIVER)
            .expect("receiver chunk");
        let wall = world
            .get::<ChunkMeshes>(receiver)
            .and_then(|m| m.solid)
            .expect("solid receiver mesh");
        let handle = &world.get::<Mesh3d>(wall).expect("receiver handle").0;
        let mesh = world
            .resource::<Assets<Mesh>>()
            .get(handle)
            .expect("receiver asset");
        // x=33 is x=1 in the receiving chunk. Ignore sky light and vertex AO.
        let vertices =
            common::decode_mesh(mesh).expect("packed terrain vertices");
        let corner = vertices.iter().find(|v| {
            v.normal() == Vec3::NEG_X && v.position == Vec3::new(1., 16., 16.)
        });
        (corner.expect("receiver wall").light >> 2) & 15
    }

    /// Start replication at the actual source revision, including any earlier local edits.
    fn baseline(&mut self) -> (&mut World, Entity, ChunkRevision) {
        let world = self.app.world_mut();
        world.insert_resource(RemoteWorld);
        let entity = *world
            .resource::<ChunkMap>()
            .0
            .get(&ChunkPos::default())
            .expect("source chunk");
        let base =
            *world.get::<ChunkRevision>(entity).expect("source revision");
        (world, entity, base)
    }

    /// Replicate one ordered revision against the same baseline as the mesh workers.
    fn delta<const N: usize>(&mut self, edits: [(u32, BlockId); N]) {
        let (world, _, base) = self.baseline();
        let edits = edits.map(|(x, id)| {
            let local = LocalPos::new(x, 16, 16).expect("tunnel cell");
            (local.index() as u16, CellEdit::Set(id))
        });
        assert!(RemoteChunks(world).apply_delta(
            ChunkPos::default(),
            base,
            ChunkRevision(base.0 + 1),
            &edits,
        ));
        world.flush();
    }

    /// Replace a baseline without going through the delta handler.
    fn snapshot(&mut self, x: u32, id: BlockId) {
        let (world, entity, base) = self.baseline();
        let mut chunk =
            Arc::clone(&world.get::<ChunkData>(entity).expect("source data").0);
        Arc::make_mut(&mut chunk)
            .set(LocalPos::new(x, 16, 16).expect("tunnel cell"), id);
        RemoteChunks(world).install_snapshot(
            ChunkPos::default(),
            ChunkRevision(base.0 + 1),
            chunk,
        );
        world.flush();
    }
}

/// A replicated interior lamp must light and unlight the same face as a local edit.
#[test]
fn interior_delta_matches_local_light_and_removal() {
    let mut tunnel = Tunnel::new();
    for (id, expected) in [(tunnel.lamp, 10), (tunnel.stone, 0)] {
        tunnel
            .app
            .world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(Tunnel::SOURCE, id)
            })
            .expect("local editor")
            .expect("local edit");
        assert_eq!(tunnel.light(), expected);
    }
    tunnel.delta([(27, tunnel.lamp)]);
    assert_eq!(tunnel.light(), 10);
    tunnel.delta([(27, tunnel.stone)]);
    assert_eq!(tunnel.light(), 0);
}

/// Blocking and reopening the path changes light without changing any emitter.
#[test]
fn interior_wall_deltas_occlude_and_restore_snapshot_light() {
    let mut tunnel = Tunnel::new();
    tunnel.snapshot(27, tunnel.lamp);
    assert_eq!(tunnel.light(), 10);
    tunnel.delta([(29, tunnel.stone)]);
    assert_eq!(tunnel.light(), 0);
    tunnel.delta([(29, BlockId::AIR)]);
    assert_eq!(tunnel.light(), 10);
    tunnel.snapshot(27, tunnel.stone);
    assert_eq!(tunnel.light(), 0);
}

/// Keep boundary invalidation even when multiple cells change in a single revision.
#[test]
fn boundary_delta_updates_the_receiver() {
    let mut tunnel = Tunnel::new();
    tunnel.delta([(27, tunnel.lamp), (31, tunnel.lamp)]);
    assert_eq!(tunnel.light(), 14);
    tunnel.delta([(27, tunnel.stone), (31, BlockId::AIR)]);
    assert_eq!(tunnel.light(), 0);
    // An idempotent boundary write must advance the revision without another mesh job.
    let (world, owner, before) = tunnel.baseline();
    // An in-flight reader should not force a copy when only the revision changes.
    let shared = Arc::clone(&world.get::<ChunkData>(owner).unwrap().0);
    tunnel.delta([(31, BlockId::AIR)]);
    let world = tunnel.app.world();
    let receiver = world.resource::<ChunkMap>().0[&Tunnel::RECEIVER];
    assert_eq!(
        world.get::<ChunkRevision>(owner),
        Some(&ChunkRevision(before.0 + 1))
    );
    assert!(world.get::<NeedsMesh>(owner).is_none());
    assert!(world.get::<NeedsMesh>(receiver).is_none());
    assert!(Arc::ptr_eq(
        &shared,
        &world.get::<ChunkData>(owner).unwrap().0
    ));
}

/// Light reaching x=26 from x=14 has too little range left to reach the mesh halo.
#[test]
fn distant_edits_leave_the_receiver_clean() {
    let mut tunnel = Tunnel::new();
    let receiver =
        tunnel.app.world().resource::<ChunkMap>().0[&Tunnel::RECEIVER];
    tunnel.delta([(14, tunnel.lamp)]);
    assert!(tunnel.app.world().get::<NeedsMesh>(receiver).is_none());
    tunnel.delta([(26, BlockId::AIR)]);
    assert!(tunnel.app.world().get::<NeedsMesh>(receiver).is_none());
    tunnel.snapshot(14, tunnel.stone);
    assert!(tunnel.app.world().get::<NeedsMesh>(receiver).is_none());
}
