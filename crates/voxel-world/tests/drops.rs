//! Physical stacks, their presentation, and chunk ownership.
#[allow(
    dead_code,
    reason = "only the registry is shared with the streaming fixture"
)]
mod common;

use bevy::{prelude::*, state::app::StatesPlugin, time::TimeUpdateStrategy};
use std::{sync::Arc, time::Duration};
use voxel_assets::{Blocks, GameState};
use voxel_block::{BlockId, Face};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_inventory::ItemStack;
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_world::{
    ChunkCoord, ChunkData, ChunkMap, DroppedItem, DroppedItemPlugin,
};

/// Builds an air chunk with an entire slab layer immediately beneath its test bodies.
fn scene() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        AssetPlugin::default(),
        DroppedItemPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<VoxelMaterial>()
    .init_resource::<ChunkMap>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1. / 64.),
    ))
    .insert_state(GameState::InGame);
    let materials = app.world().resource::<Assets<VoxelMaterial>>();
    app.insert_resource(VoxelMaterials {
        solid: materials.reserve_handle(),
        cutout: materials.reserve_handle(),
        translucent: materials.reserve_handle(),
    });
    let blocks = common::registry();
    let slab = blocks.default_state(
        blocks
            .block_by_name("slab")
            .expect("fixture includes a slab"),
    );
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    for x in 0..8 {
        for z in 0..8 {
            chunk.set(ChunkPos::from_world(IVec3::new(x, 0, z)).1, slab);
        }
    }
    app.insert_resource(Blocks(Arc::new(blocks)));
    load(&mut app, ChunkPos::default(), Arc::new(chunk));
    app.update();
    app
}

/// Installs a chunk through the same public components consumed by streaming.
fn load(app: &mut App, pos: ChunkPos, data: Arc<Chunk>) {
    let entity = app
        .world_mut()
        .spawn((ChunkCoord(pos), ChunkData(data)))
        .id();
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .insert(pos, entity);
}

/// Spawns a known stack without coupling its launch to player input.
fn spawn(app: &mut App, kind: &str, count: u8, position: Vec3) -> Entity {
    let block = app
        .world()
        .resource::<Blocks>()
        .0
        .block_by_name(kind)
        .expect("fixture knows the item kind");
    let item =
        DroppedItem::new(ItemStack { block, count }, position, Vec3::ZERO)
            .expect("fixture spawns a valid stack");
    let id = item.spawn(&mut app.world_mut().commands());
    app.world_mut().flush();
    id
}

/// A mined block arcs outward and lands at the top of the authored half-height collider.
#[test]
fn mined_item_arcs_and_spins_on_a_slab() {
    let mut app = scene();
    let block = app
        .world()
        .resource::<Blocks>()
        .0
        .block_by_name("stone")
        .unwrap();
    let drop =
        DroppedItem::mined(block, IVec3::new(2, 1, 2), Face::East).unwrap();
    let start = drop.position();
    let id = drop.spawn(&mut app.world_mut().commands());
    for _ in 0..12 {
        app.update();
    }
    let airborne = app.world().get::<DroppedItem>(id).unwrap().position();
    assert!(airborne.y > start.y + 0.25 && airborne.x > start.x);
    for _ in 0..90 {
        app.update();
    }
    let resting = app.world().get::<DroppedItem>(id).unwrap().position();
    assert!((resting.y - 0.65).abs() < 0.002, "landed at {resting:?}");
    let pose = *app.world().get::<Transform>(id).unwrap();
    for _ in 0..16 {
        app.update();
    }
    assert_eq!(
        app.world().get::<DroppedItem>(id).unwrap().position(),
        resting
    );
    let next = app.world().get::<Transform>(id).unwrap();
    assert_ne!(next.rotation, pose.rotation);
    assert!((resting.y..=resting.y + 0.051).contains(&next.translation.y));
}

/// Model handles are shared by kind, and glass uses the blended terrain material.
#[test]
fn drops_share_model_geometry_and_select_material_by_layer() {
    let mut app = scene();
    let a = spawn(&mut app, "slab", 1, Vec3::new(1., 2., 2.));
    let b = spawn(&mut app, "slab", 1, Vec3::new(4., 2., 2.));
    let glass = spawn(&mut app, "glass", 1, Vec3::new(6., 2., 2.));
    app.update();
    let w = app.world();
    let slab_mesh = w.get::<Mesh3d>(a).unwrap();
    assert_eq!(slab_mesh.0, w.get::<Mesh3d>(b).unwrap().0);
    assert_ne!(slab_mesh.0, w.get::<Mesh3d>(glass).unwrap().0);
    let mesh = w.resource::<Assets<Mesh>>().get(&slab_mesh.0).unwrap();
    let positions = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .unwrap()
        .as_float3()
        .unwrap();
    assert_eq!(positions.len(), 24);
    assert!(positions.iter().all(|p| (-0.5..=0.).contains(&p[1])));
    assert!(
        mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0)
            && mesh.contains_attribute(Mesh::ATTRIBUTE_UV_1)
    );
    let materials = w.resource::<VoxelMaterials>();
    assert_eq!(
        w.get::<MeshMaterial3d<VoxelMaterial>>(a).unwrap().0,
        materials.solid
    );
    assert_eq!(
        w.get::<MeshMaterial3d<VoxelMaterial>>(glass).unwrap().0,
        materials.translucent
    );
}

/// Stacks in adjacent grid cells can merge without mixing kinds or exceeding one slot.
#[test]
fn merging_respects_distance_kind_and_capacity() {
    let mut app = scene();
    for (kind, count, x) in [
        ("stone", 60, 1.9),
        ("stone", 10, 2.1),
        ("stone", 3, 2.2),
        ("glass", 1, 2.1),
        ("stone", 2, 4.1),
    ] {
        spawn(&mut app, kind, count, Vec3::new(x, 1.5, 2.));
    }
    for _ in 0..64 {
        app.update();
    }
    let world = app.world_mut();
    let mut sizes: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .map(|item| item.stack().count)
        .collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [1, 2, 9, 64]);
}

/// Unloading and reloading resumes the exact physical stack once, with its original pickup delay.
#[test]
fn streaming_parks_and_resumes_airborne_stacks() {
    let mut app = scene();
    let id = spawn(&mut app, "stone", 9, Vec3::new(4., 6., 4.));
    app.update();
    let pos = ChunkPos::default();
    let chunk = app
        .world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .remove(&pos)
        .unwrap();
    let data = Arc::clone(&app.world().get::<ChunkData>(chunk).unwrap().0);
    app.world_mut().despawn(chunk);
    app.update();
    assert!(app.world().get::<DroppedItem>(id).is_none());
    for _ in 0..64 {
        app.update();
    }
    load(&mut app, pos, data);
    app.update();
    let world = app.world_mut();
    let item = world.query::<&DroppedItem>().single(world).unwrap();
    assert_eq!(item.stack().count, 9);
    assert!(!item.ready());
    let height = item.position().y;
    assert!((5.95..6.).contains(&height));
    app.update();
    let world = app.world_mut();
    assert!(
        world
            .query::<&DroppedItem>()
            .single(world)
            .unwrap()
            .position()
            .y
            < height
    );
}

/// Placing a block into a resting stack ejects it and removing its new support wakes it.
#[test]
fn placement_moves_the_stack_clear_and_support_removal_wakes_it() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_world::VoxelWorld;
    let mut app = scene();
    let id = spawn(&mut app, "stone", 7, Vec3::new(2.5, 2., 2.5));
    let reg = &app.world().resource::<Blocks>().0;
    let stone = reg.default_state(reg.block_by_name("stone").unwrap());
    for _ in 0..90 {
        app.update();
    }
    let cell = IVec3::new(2, 0, 2);
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(cell, stone)
        })
        .unwrap()
        .unwrap();
    for _ in 0..45 {
        app.update();
    }
    let drop = app.world().get::<DroppedItem>(id).unwrap();
    assert_eq!(drop.stack().count, 7);
    assert!(
        drop.position().y >= 1.149,
        "item enclosed at {}",
        drop.position()
    );
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(cell, BlockId::AIR)
        })
        .unwrap()
        .unwrap();
    for _ in 0..12 {
        app.update();
    }
    assert!(app.world().get::<DroppedItem>(id).unwrap().position().y < 1.);
}

/// A flying stack remains discoverable at a chunk edge and after moving entirely into the next chunk.
#[test]
fn edits_find_stacks_across_chunk_boundaries() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_world::VoxelWorld;
    let mut app = scene();
    load(
        &mut app,
        ChunkPos(IVec3::X),
        Arc::new(Chunk::Uniform(BlockId::AIR)),
    );
    let registry = &app.world().resource::<Blocks>().0;
    let kind = registry.block_by_name("stone").unwrap();
    let stone = registry.default_state(kind);
    let seam = Chunk::SIZE as f32;
    let set_solid = |app: &mut App, cell| {
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, stone)
            })
            .unwrap()
            .unwrap();
    };
    // The new solid is in chunk zero and touches a stack centered in chunk one.
    let edge = spawn(&mut app, "stone", 3, Vec3::new(seam + 0.05, 4.5, 5.5));
    set_solid(&mut app, IVec3::new(Chunk::SIZE - 1, 4, 5));
    assert!(
        app.world().get::<DroppedItem>(edge).unwrap().position().x
            >= seam + 0.15
    );
    let flying = DroppedItem::new(
        ItemStack {
            block: kind,
            count: 1,
        },
        Vec3::new(seam - 1., 15., 8.5),
        Vec3::X * 12.,
    )
    .unwrap()
    .spawn(&mut app.world_mut().commands());
    for _ in 0..20 {
        app.update();
    }
    let before = app.world().get::<DroppedItem>(flying).unwrap().position();
    let cell = before.floor().as_ivec3();
    assert!(cell.x > Chunk::SIZE);
    set_solid(&mut app, cell);
    let after = app.world().get::<DroppedItem>(flying).unwrap().position();
    assert_ne!(
        after.floor().as_ivec3(),
        cell,
        "stack crossed the boundary at {before}"
    );
}

/// Isolated resting stacks stop publishing physics changes when the pickup grace period expires.
#[test]
fn settled_stacks_sleep_until_the_terrain_changes() {
    let mut app = scene();
    let id = spawn(&mut app, "stone", 3, Vec3::new(2.5, 2., 2.5));
    for _ in 0..90 {
        app.update();
    }
    let last = app
        .world()
        .entity(id)
        .get_ref::<DroppedItem>()
        .unwrap()
        .last_changed();
    for _ in 0..35 {
        app.update();
    }
    assert_eq!(
        last,
        app.world()
            .entity(id)
            .get_ref::<DroppedItem>()
            .unwrap()
            .last_changed()
    );
}

/// A stationary shared model follows successive cave, lamp and open-sky mesh publications.
#[test]
fn rendered_stack_tracks_the_light_of_its_cell() {
    use bevy::{ecs::system::RunSystemOnce, mesh::MeshTag};
    use voxel_world::VoxelWorld;
    let cell = IVec3::new(7, 121, 7);
    let mut app = common::test_app(1);
    common::move_anchor(&mut app, cell.as_vec3());
    assert!(common::run_until(&mut app, 3000, |a| {
        let map = a.world().resource::<ChunkMap>();
        map.0
            .get(&ChunkPos::from_world(cell).0)
            .is_some_and(|&id| a.world().get::<ChunkData>(id).is_some())
    }));
    let r = &app.world().resource::<Blocks>().0;
    let stone = r.default_state(r.block_by_name("stone").unwrap());
    let lamp = r.default_state(r.block_by_name("lamp").unwrap());
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            for side in Face::ALL {
                w.set_block(cell + side.normal(), stone).unwrap();
            }
            w.set_block(cell, BlockId::AIR).unwrap();
        })
        .unwrap();
    let id = spawn(&mut app, "stone", 1, cell.as_vec3() + Vec3::splat(0.5));
    let wait_light = |a: &mut App, expected: u32| {
        common::run_until(a, 3000, |a| {
            a.world()
                .get::<MeshTag>(id)
                .is_some_and(|tag| tag.value == expected)
        })
    };
    assert!(
        wait_light(&mut app, 0xf0),
        "sealed cell must have zero sky and lamp light"
    );
    let handle = app.world().get::<Mesh3d>(id).unwrap().0.clone();
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(cell + IVec3::X, lamp)
        })
        .unwrap()
        .unwrap();
    assert!(
        wait_light(&mut app, 0xfe),
        "adjacent lamp contributes level 14"
    );
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(cell + IVec3::X, stone).unwrap();
            w.set_block(cell + IVec3::Y, BlockId::AIR).unwrap();
        })
        .unwrap();
    assert!(wait_light(&mut app, 0), "roof removal admits full skylight");
    assert_eq!(app.world().get::<Mesh3d>(id).unwrap().0, handle);
}

/// A player cannot seal the last free cell around a stack when all six escape directions are occupied.
#[test]
fn a_fully_enclosing_edit_preserves_the_cell_and_item() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_world::{EditError, ReadVoxels, VoxelWorld};
    let mut app = scene();
    let cell = IVec3::new(3, 3, 3);
    let r = &app.world().resource::<Blocks>().0;
    let stone = r.default_state(r.block_by_name("stone").unwrap());
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            for side in Face::ALL {
                w.set_block(cell + side.normal(), stone).unwrap();
            }
        })
        .unwrap();
    let id = spawn(&mut app, "glass", 5, cell.as_vec3() + Vec3::splat(0.5));
    let (edit, block) = app
        .world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            (w.set_block(cell, stone), w.block(cell))
        })
        .unwrap();
    assert!(matches!(edit,Err(EditError::Obstructed(at)) if at==cell));
    assert_eq!(block, Some(BlockId::AIR));
    assert_eq!(app.world().get::<DroppedItem>(id).unwrap().stack().count, 5);
}

/// Chunk arrivals wake objects that were resting on the temporary solid streaming boundary.
#[test]
fn loading_air_below_a_sleeping_stack_removes_its_temporary_support() {
    let mut app = scene();
    let id = spawn(&mut app, "glass", 1, Vec3::new(12.5, 1., 12.5));
    for _ in 0..64 {
        app.update();
    }
    assert!(
        (app.world().get::<DroppedItem>(id).unwrap().position().y - 0.15).abs()
            < 0.001
    );
    let below = ChunkPos(IVec3::NEG_Y);
    let chunk = app
        .world_mut()
        .spawn((
            ChunkCoord(below),
            ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))),
        ))
        .id();
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .insert(below, chunk);
    for _ in 0..32 {
        app.update();
    }
    assert!(app.world().get::<DroppedItem>(id).unwrap().position().y < -1.);
}

/// A previously full, sleeping stack re-enters the merge index after a partial pickup.
#[test]
fn partial_pickup_reopens_a_full_stack_for_neighbor_merges() {
    use voxel_inventory::Container;
    let mut app = scene();
    let full = spawn(&mut app, "stone", 64, Vec3::new(2.1, 2., 2.));
    spawn(&mut app, "stone", 8, Vec3::new(1.9, 2., 2.));
    for _ in 0..80 {
        app.update();
    }
    let mut ground = app.world_mut().get_mut::<DroppedItem>(full).unwrap();
    let mut bag = Container::<1>::default();
    assert_eq!(
        bag.insert(ItemStack {
            block: ground.stack().block,
            count: 60
        }),
        0
    );
    assert_eq!(ground.collect_into(&mut bag), 4);
    for _ in 0..3 {
        app.update();
    }
    let w = app.world_mut();
    let mut counts: Vec<_> = w
        .query::<&DroppedItem>()
        .iter(w)
        .map(|d| d.stack().count)
        .collect();
    counts.sort_unstable();
    assert_eq!(counts, [4, 64]);
}

/// Replacing the public mutable component immediately before editing must not strand it in stone.
#[test]
fn a_mutable_stack_replacement_can_be_displaced_in_its_new_chunk() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_world::VoxelWorld;
    let mut app = scene();
    load(
        &mut app,
        ChunkPos(IVec3::X),
        Arc::new(Chunk::Uniform(BlockId::AIR)),
    );
    let registry = &app.world().resource::<Blocks>().0;
    let kind = registry.block_by_name("stone").unwrap();
    let stone = registry.default_state(kind);
    let stack = ItemStack {
        block: kind,
        count: 3,
    };
    let at = |cell: IVec3| {
        DroppedItem::new(stack, cell.as_vec3() + Vec3::splat(0.5), Vec3::ZERO)
            .unwrap()
    };
    let id = app.world_mut().spawn(at(IVec3::splat(5))).id();
    let cell = IVec3::new(44, 10, 10);
    *app.world_mut().get_mut::<DroppedItem>(id).unwrap() = at(cell);
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, stone)
        })
        .unwrap()
        .unwrap();
    let item = app.world().get::<DroppedItem>(id).unwrap();
    assert_ne!(item.position().floor().as_ivec3(), cell);
    assert_eq!(item.stack(), stack);

    // A ParamSet can release and reacquire the editor around a mutable write within one tick.
    let other = IVec3::new(55, 10, 10);
    let replacement = at(other);
    app.world_mut()
        .run_system_once(
            move |mut params: ParamSet<
                '_,
                '_,
                (VoxelWorld<'_, '_>, Query<'_, '_, &mut DroppedItem>),
            >| {
                params.p0().set_block(cell, BlockId::AIR).unwrap();
                *params.p1().get_mut(id).unwrap() = replacement;
                params.p0().set_block(other, stone).unwrap();
            },
        )
        .unwrap();
    assert_ne!(
        app.world()
            .get::<DroppedItem>(id)
            .unwrap()
            .position()
            .floor()
            .as_ivec3(),
        other
    );
}

/// ChunkMap-only terrain still parks its occupants when its data disappears before streaming runs.
#[test]
fn a_chunk_without_coordinate_metadata_still_parks_its_drops() {
    let mut app = scene();
    let id = spawn(&mut app, "stone", 7, Vec3::splat(4.5));
    let world = app.world_mut();
    let pos = ChunkPos::default();
    let chunk = world.resource::<ChunkMap>().0[&pos];
    world.entity_mut(chunk).remove::<ChunkCoord>();
    world.entity_mut(chunk).remove::<ChunkData>();
    world.run_schedule(Update);
    assert!(world.get::<DroppedItem>(id).is_none());
    load(&mut app, pos, Arc::new(Chunk::Uniform(BlockId::AIR)));
    let world = app.world_mut();
    world.run_schedule(Update);
    assert_eq!(
        world
            .query::<&DroppedItem>()
            .single(world)
            .unwrap()
            .stack()
            .count,
        7
    );
}

/// A raw relocation into a departing chunk is parked once, even if another chunk loads simultaneously.
#[test]
fn simultaneous_streaming_parks_the_current_owner_and_leaves_remote_drops_alone()
 {
    let mut app = scene();
    let owner = ChunkPos(IVec3::X);
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    load(&mut app, owner, Arc::clone(&air));
    let id = spawn(&mut app, "stone", 3, Vec3::splat(5.5));
    let stays = spawn(&mut app, "stone", 2, Vec3::splat(9.5));
    let world = app.world_mut();
    world.run_schedule(Update);
    let center = Vec3::new(32.05, 10.5, 10.5);
    let mut item = world.get_mut::<DroppedItem>(id).unwrap();
    *item = DroppedItem::new(item.stack(), center, Vec3::ZERO).unwrap();
    let chunk = world.resource_mut::<ChunkMap>().0.remove(&owner).unwrap();
    world.despawn(chunk);
    load(&mut app, ChunkPos(IVec3::Y), Arc::clone(&air));
    app.world_mut().run_schedule(Update);
    assert!(app.world().get::<DroppedItem>(id).is_none());
    assert_eq!(
        app.world().get::<DroppedItem>(stays).unwrap().position(),
        Vec3::splat(9.5)
    );
    load(&mut app, owner, air);
    let world = app.world_mut();
    world.run_schedule(Update);
    let restored: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .filter(|item| item.stack().count == 3)
        .collect();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].position(), center);
}
