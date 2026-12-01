//! Starter chest placement through the normal player and world-edit systems.
mod common;

use std::sync::Arc;

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_world::{ChunkData, ChunkMap, Generator, ReadVoxels, VoxelWorld};

/// Installs the actual default-seed terrain for a candidate and all its vertical neighbors.
fn load_terrain(app: &mut App, cell: IVec3) {
    for height in [cell.y - 1, cell.y, cell.y + 1] {
        let pos = ChunkPos::from_world(cell.with_y(height)).0;
        if app.world().resource::<ChunkMap>().0.contains_key(&pos) {
            continue;
        }
        let chunk = app.world().resource::<Generator>().0.generate(pos);
        let entity = app.world_mut().spawn(ChunkData(Arc::new(chunk))).id();
        app.world_mut()
            .resource_mut::<ChunkMap>()
            .0
            .insert(pos, entity);
    }
}

/// Starter placement waits for terrain and player clearance, then runs exactly once.
#[test]
fn starter_chest_waits_for_clearance_and_is_not_replaced_after_breaking() {
    let mut app = common::player_app_with_registry(
        false,
        common::registry_with_chest("chest"),
    );
    // Reproduce the game schedule: player edits precede streaming and its chunk-collection phase.
    app.configure_sets(
        Update,
        (
            voxel_player::PlayerSet::Interact,
            voxel_world::StreamingSet::Plan,
            voxel_world::StreamingSet::Dispatch,
            voxel_world::StreamingSet::Collect,
        )
            .chain(),
    );
    // The north candidate intersects tree leaves; the northeast one is clear.
    let cell = IVec3::new(2, 51, -2);
    load_terrain(&mut app, IVec3::new(0, 55, -3));
    load_terrain(&mut app, cell);
    common::place_player(&mut app, cell.as_vec3() + Vec3::new(0.5, 0., 0.5));
    app.update();
    let block = move |world: VoxelWorld<'_, '_>| world.block(cell);
    assert_eq!(
        app.world_mut().run_system_once(block).unwrap(),
        Some(BlockId::AIR)
    );
    common::place_player(&mut app, Vec3::new(0.5, 54., 0.5));
    app.update();
    assert_eq!(
        app.world_mut().run_system_once(block).unwrap(),
        Some(common::id(&app, "chest"))
    );
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, BlockId::AIR)
        })
        .unwrap()
        .unwrap();
    app.update();
    assert_eq!(
        app.world_mut().run_system_once(block).unwrap(),
        Some(BlockId::AIR)
    );
}

/// Custom storage blocks are available without opting a pack into the starter chest.
#[test]
fn pack_without_the_named_starter_chest_keeps_its_original_terrain() {
    let mut app = common::player_app(false);
    let cell = IVec3::new(2, 51, -2);
    load_terrain(&mut app, IVec3::new(0, 55, -3));
    load_terrain(&mut app, cell);
    app.update();
    let block = app
        .world_mut()
        .run_system_once(move |world: VoxelWorld<'_, '_>| world.block(cell))
        .unwrap();
    assert_eq!(block, Some(BlockId::AIR));
}
