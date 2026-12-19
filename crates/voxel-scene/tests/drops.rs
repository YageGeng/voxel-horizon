//! Physical stacks, their presentation, and chunk ownership.
#[allow(
    dead_code,
    reason = "only the registry is shared with the streaming fixture"
)]
mod common;

use bevy::{prelude::*, state::app::StatesPlugin, time::TimeUpdateStrategy};
use std::{sync::Arc, time::Duration};
use voxel_assets::{Blocks, Items};
use voxel_block::{BlockId, Face, ItemDisplay};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::GameState;
use voxel_inventory::{Container, ItemStack};
use voxel_render::{ItemSurface, VoxelMaterial, VoxelMaterials};
use voxel_scene::DroppedItemPlugin;
use voxel_world::{ChunkCoord, ChunkData, ChunkMap, DroppedItem};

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
    app.insert_resource(
        VoxelMaterials::builder()
            .solid(materials.reserve_handle())
            .cutout(materials.reserve_handle())
            .plants(materials.reserve_handle())
            .translucent(materials.reserve_handle())
            .build(),
    );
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
    app.insert_resource(Items(Arc::new(common::pickaxe_items(
        &blocks,
        ItemDisplay::default(),
    ))));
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
    let item = common::item(app, kind);
    let item =
        DroppedItem::new(ItemStack::new(item, count), position, Vec3::ZERO)
            .expect("fixture spawns a valid stack");
    let id = item.spawn(&mut app.world_mut().commands());
    app.world_mut().flush();
    id
}

/// Held and dropped instances of one mesh use different physical columns.
/// Metadata may arrive later than the light field, without changing either item.
#[test]
fn item_tags_follow_the_physical_drop_and_the_holder() {
    use bevy::mesh::MeshTag;
    use voxel_chunk::{Biome, BiomeTile};
    use voxel_scene::{ChunkIllumination, LightFrom};
    let mut app = scene();
    let drop = spawn(&mut app, "slab", 1, Vec3::new(1.5, 1., 3.5));
    let world = app.world_mut();
    let chunk = world.resource::<ChunkMap>().0[&ChunkPos::default()];
    world
        .entity_mut(chunk)
        .insert(ChunkIllumination(Some(voxel_mesh::CellLights::default())));
    let holder = world
        .spawn(GlobalTransform::from_translation(Vec3::new(6., 1., 3.)))
        .id();
    let hand = world
        .spawn((
            LightFrom(holder),
            Visibility::Hidden,
            GlobalTransform::from_translation(Vec3::new(1., 1., 3.)),
        ))
        .id();
    app.update();
    let tags = |app: &App| {
        [drop, hand].map(|id| app.world().get::<MeshTag>(id).unwrap().value)
    };
    let old = tags(&app);
    let cells = std::array::from_fn(|i| {
        if i % 32 < 4 {
            Biome::Meadow
        } else {
            Biome::Savanna
        }
    });
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .set_biomes(IVec2::ZERO, Arc::new(BiomeTile { cells }));
    app.update();
    let [meadow, dry] =
        [Biome::Meadow, Biome::Savanna].map(|b| u32::from(b as u8) + 1);
    let current = tags(&app);
    assert_eq!(current.map(|tag| tag >> 8), [meadow, dry]);
    assert_eq!(current.map(|tag| tag & 255), old);
    app.world_mut()
        .entity_mut(holder)
        .insert(GlobalTransform::from_translation(Vec3::new(2., 1., 3.)));
    app.update();
    assert_eq!(tags(&app).map(|tag| tag >> 8), [meadow, meadow]);
}

/// A mined block arcs outward and lands at the top of the authored half-height collider.
#[test]
fn mined_item_arcs_and_spins_on_a_slab() {
    let mut app = scene();
    let stone = common::item(&app, "stone");
    let drop =
        DroppedItem::mined(stone, IVec3::new(2, 1, 2), Face::East).unwrap();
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

/// Model handles are shared by kind, and glass draws on the blended render layer.
#[test]
fn drops_share_model_geometry_and_keep_their_render_layer() {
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
    let vertices = common::decode_mesh(mesh).unwrap();
    assert_eq!(vertices.len(), 24);
    // Item models read their light from the instance tag; a lost flag renders them black.
    assert!(vertices.iter().all(|v| v.item_light));
    assert!(vertices.iter().all(|v| (-0.5..=0.).contains(&v.position.y)));
    assert_eq!(mesh.attributes().count(), 1);
    // The renderer attaches the material of the family in use to these layers.
    assert_eq!(
        w.get::<ItemSurface>(a),
        Some(&ItemSurface(voxel_block::Layer::Opaque))
    );
    assert_eq!(
        w.get::<ItemSurface>(glass),
        Some(&ItemSurface(voxel_block::Layer::Translucent))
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
        ItemStack::new(common::item(&app, "stone"), 1),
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
                // The low byte is the unchanged sky/lamp pair, above it is the biome row.
                .is_some_and(|tag| tag.value & 255 == expected)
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
    // Rest the stack on the unloaded row 1 from row 2: row -1 is now outside the world.
    load(
        &mut app,
        ChunkPos(IVec3::new(0, 2, 0)),
        Arc::new(Chunk::Uniform(BlockId::AIR)),
    );
    let floor = (2 * Chunk::SIZE) as f32;
    let id = spawn(&mut app, "glass", 1, Vec3::new(12.5, floor + 1., 12.5));
    for _ in 0..64 {
        app.update();
    }
    assert!(
        (app.world().get::<DroppedItem>(id).unwrap().position().y
            - (floor + 0.15))
            .abs()
            < 0.001
    );
    let below = ChunkPos(IVec3::Y);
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
    assert!(
        app.world().get::<DroppedItem>(id).unwrap().position().y < floor - 1.
    );
}

/// A previously full, sleeping stack re-enters the merge index after a partial pickup.
#[test]
fn partial_pickup_reopens_a_full_stack_for_neighbor_merges() {
    let mut app = scene();
    let full = spawn(&mut app, "stone", 64, Vec3::new(2.1, 2., 2.));
    spawn(&mut app, "stone", 8, Vec3::new(1.9, 2., 2.));
    for _ in 0..80 {
        app.update();
    }
    let mut ground = app.world_mut().get_mut::<DroppedItem>(full).unwrap();
    let mut bag = Container::<1>::default();
    assert_eq!(bag.insert(ItemStack::new(ground.stack().item, 60)), 0);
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
    let stack = ItemStack::new(common::item(&app, "stone"), 3);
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

/// Two thrown pickaxes never merge on the ground, and each returns as a whole item.
#[test]
fn thrown_pickaxes_stay_separate_and_return_whole() {
    let mut app = scene();
    let pick = common::item(&app, "stone_pickaxe");
    let a = spawn(&mut app, "stone_pickaxe", 1, Vec3::new(2.0, 1.5, 2.));
    let b = spawn(&mut app, "stone_pickaxe", 1, Vec3::new(2.1, 1.5, 2.));
    for _ in 0..80 {
        app.update();
    }
    let w = app.world_mut();
    let stacks: Vec<_> = w
        .query::<&DroppedItem>()
        .iter(w)
        .map(DroppedItem::stack)
        .collect();
    assert_eq!(stacks, [ItemStack::new(pick, 1); 2]);
    let mut bag = Container::<2>::default();
    for id in [a, b] {
        let mut ground = app.world_mut().get_mut::<DroppedItem>(id).unwrap();
        assert_eq!(ground.collect_into(&mut bag), 1);
    }
    for slot in 0..2 {
        assert_eq!(bag.stack(slot), Some(ItemStack::new(pick, 1)));
    }
}

/// Drops keep their physical size while the pickaxe model follows its ground pose.
#[test]
fn dropped_pickaxe_renders_at_its_ground_pose() {
    let mut app = scene();
    let display = ItemDisplay {
        ground: voxel_block::DisplayTransform {
            scale: Vec3::splat(2.),
            ..default()
        },
        ..default()
    };
    let blocks = Arc::clone(&app.world().resource::<Blocks>().0);
    app.insert_resource(Items(Arc::new(common::pickaxe_items(
        &blocks, display,
    ))));
    let pick = spawn(&mut app, "stone_pickaxe", 1, Vec3::new(2., 1.5, 2.));
    let stone = spawn(&mut app, "stone", 1, Vec3::new(5., 1.5, 5.));
    for _ in 0..3 {
        app.update();
    }
    let w = app.world();
    for (id, scale) in [(pick, 0.30 * 2.), (stone, 0.30)] {
        assert!(w.get::<Mesh3d>(id).is_some());
        let actual = w.get::<Transform>(id).unwrap().scale;
        assert!(actual.abs_diff_eq(Vec3::splat(scale), 1e-6), "{actual}");
    }
}

/// A model scaled up for the ground still rests on the floor of its physical box while it bobs.
#[test]
fn scaled_ground_models_rest_on_the_drop_floor() {
    let mut app = scene();
    let display = ItemDisplay {
        ground: voxel_block::DisplayTransform {
            scale: Vec3::splat(2.),
            ..default()
        },
        ..default()
    };
    let blocks = Arc::clone(&app.world().resource::<Blocks>().0);
    app.insert_resource(Items(Arc::new(common::pickaxe_items(
        &blocks, display,
    ))));
    let pick = spawn(&mut app, "stone_pickaxe", 1, Vec3::new(2., 1.5, 2.));
    for frame in 0..200 {
        app.update();
        let w = app.world();
        let floor =
            w.get::<DroppedItem>(pick).unwrap().position().y - 0.30 / 2.;
        let model = w.get::<Transform>(pick).unwrap();
        // The extruded test sprite fills its square, spanning half its scale below the center.
        let bottom = model.translation.y - 0.5 * model.scale.y;
        if frame > 2 {
            assert!(
                bottom >= floor - 1e-4,
                "frame {frame}: {bottom} < {floor}"
            );
        }
    }
}

/// Items parented to a moving body light from their own world cell, hidden until sampled.
#[test]
fn child_items_sample_their_world_cell() {
    use bevy::{ecs::system::RunSystemOnce, mesh::MeshTag};
    use voxel_scene::ItemRenderer;
    use voxel_world::VoxelWorld;
    let cell = IVec3::new(7, 121, 7);
    let mut app = common::test_app(1);
    app.add_plugins(bevy::transform::TransformPlugin);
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
    // A sealed cell lit only by an adjacent lamp has a light word no other cell shares.
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            for side in Face::ALL {
                w.set_block(cell + side.normal(), stone).unwrap();
            }
            w.set_block(cell + IVec3::X, lamp).unwrap();
            w.set_block(cell, BlockId::AIR).unwrap();
        })
        .unwrap();
    let item = common::item(&app, "stone_pickaxe");
    let visual = app
        .world_mut()
        .run_system_once(move |mut r: ItemRenderer<'_>| r.visual(item))
        .unwrap()
        .expect("pickaxe has a model");
    let parent = app
        .world_mut()
        .spawn((
            Transform::from_translation(cell.as_vec3() + Vec3::splat(0.5)),
            Visibility::default(),
        ))
        .id();
    let child = app
        .world_mut()
        .spawn((
            visual.lit(),
            Visibility::Hidden,
            Transform::default(),
            ChildOf(parent),
        ))
        .id();
    app.update();
    assert_eq!(
        app.world().get::<Visibility>(child),
        Some(&Visibility::Hidden)
    );
    assert!(
        common::run_until(&mut app, 3000, |a| a
            .world()
            .get::<MeshTag>(child)
            // Inspect the light independently of the new biome byte.
            .is_some_and(|tag| tag.value & 255 == 0xfe)),
        "the parent's sealed cell has no sky and level 14 lamp light"
    );
    assert_eq!(
        app.world().get::<Visibility>(child),
        Some(&Visibility::Inherited)
    );
}

/// A held item lights from its holder's cell, so pushing it into a wall never blacks it out.
#[test]
fn held_items_light_from_their_holder() {
    use bevy::{ecs::system::RunSystemOnce, mesh::MeshTag};
    use voxel_scene::{ItemRenderer, LightFrom};
    use voxel_world::VoxelWorld;
    let cell = IVec3::new(7, 121, 7);
    let mut app = common::test_app(1);
    app.add_plugins(bevy::transform::TransformPlugin);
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
            w.set_block(cell + IVec3::X, lamp).unwrap();
            w.set_block(cell, BlockId::AIR).unwrap();
        })
        .unwrap();
    let item = common::item(&app, "stone_pickaxe");
    let visual = app
        .world_mut()
        .run_system_once(move |mut r: ItemRenderer<'_>| r.visual(item))
        .unwrap()
        .expect("pickaxe has a model");
    let holder = app
        .world_mut()
        .spawn((
            Transform::from_translation(cell.as_vec3() + Vec3::splat(0.5)),
            Visibility::default(),
        ))
        .id();
    // Held a block up, inside the stone over the holder's cell.
    let held = app
        .world_mut()
        .spawn((
            visual.lit(),
            LightFrom(holder),
            Visibility::Hidden,
            Transform::from_translation(Vec3::Y),
            ChildOf(holder),
        ))
        .id();
    assert!(
        common::run_until(&mut app, 3000, |a| a
            .world()
            .get::<MeshTag>(held)
            // The same tag also carries the holder's current biome.
            .is_some_and(|tag| tag.value & 255 == 0xfe)),
        "the holder's sealed cell has no sky and level 14 lamp light"
    );
}

/// Replaces the scene's chunk with a stone bed at y = 0 under `depth` layers of water
/// sources, whose surface stands 8/9 into the top layer.
fn flood(app: &mut App, depth: i32) {
    let blocks = Arc::clone(&app.world().resource::<Blocks>().0);
    let named =
        |name| blocks.default_state(blocks.block_by_name(name).expect(name));
    let (water, stone) = (named("water"), named("stone"));
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    for x in 0..8 {
        for z in 0..8 {
            chunk.set(ChunkPos::from_world(IVec3::new(x, 0, z)).1, stone);
            for y in 1..=depth {
                chunk.set(ChunkPos::from_world(IVec3::new(x, y, z)).1, water);
            }
        }
    }
    let entity = *app
        .world()
        .resource::<ChunkMap>()
        .0
        .get(&ChunkPos::default())
        .expect("the scene's chunk");
    app.world_mut()
        .entity_mut(entity)
        .insert(ChunkData(Arc::new(chunk)));
}

/// A stack resting on a stone bed wakes when water covers it and floats up to the
/// surface, as vanilla items do.
#[test]
fn stacks_float_up_through_water() {
    let mut app = scene();
    flood(&mut app, 0);
    let id = spawn(&mut app, "stone", 1, Vec3::new(4.5, 1.3, 4.5));
    for _ in 0..32 {
        app.update();
    }
    let resting = app.world().get::<DroppedItem>(id).unwrap().position();
    assert!((resting.y - 1.15).abs() < 0.002, "{resting}");
    // Water fills y 1..=3 under its surface at 3 + 8/9.
    flood(&mut app, 3);
    // Vanilla lift and drag rise at about half a block per second.
    for _ in 0..64 * 4 {
        app.update();
    }
    let rising = app.world().get::<DroppedItem>(id).unwrap().position();
    assert!(rising.y > 1.6, "{rising}");
    for _ in 0..64 * 8 {
        app.update();
    }
    let floating = app.world().get::<DroppedItem>(id).unwrap().position();
    assert!((3.5..4.1).contains(&floating.y), "{floating}");
    assert!((floating.xz() - Vec2::splat(4.5)).length() < 1e-3);
}

/// The downward current presses the stack against the bed, but the outlet must
/// keep accelerating it sideways through the foot of the waterfall.
#[test]
fn waterfall_carries_a_stack_across_the_bed_into_the_outlet() {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_world::VoxelWorld;

    let mut app = scene();
    flood(&mut app, 0);
    let r = Arc::clone(&app.world().resource::<Blocks>().0);
    let water = r.default_state(r.block_by_name("water").unwrap());
    let stone = r.default_state(r.block_by_name("stone").unwrap());
    let falling = r.with_property(water, "level", "8").unwrap();
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            for y in 1..=4 {
                w.set_block(IVec3::new(1, y, 4), stone).unwrap();
                w.set_block(IVec3::new(2, y, 4), falling).unwrap();
            }
            for x in 3..=7 {
                let level = r
                    .with_property(water, "level", &(x - 2).to_string())
                    .unwrap();
                w.set_block(IVec3::new(x, 1, 4), level).unwrap();
            }
        })
        .unwrap();
    let id = spawn(&mut app, "stone", 1, Vec3::new(2.5, 2.75, 4.5));
    for _ in 0..112 {
        app.update();
    }
    let item = app.world().get::<DroppedItem>(id).unwrap();
    let pos = item.position();
    assert!(pos.y < 2. && pos.x > 3.2, "stack stopped at {pos}");
    assert!(item.velocity().x > 0.5, "lost horizontal momentum");
}

/// Stacks dropped into water never rest, yet still merge while they float.
#[test]
fn floating_stacks_merge() {
    let mut app = scene();
    flood(&mut app, 3);
    let first = spawn(&mut app, "stone", 1, Vec3::new(4.5, 2.5, 4.5));
    let second = spawn(&mut app, "stone", 2, Vec3::new(4.8, 2.5, 4.5));
    // Past the pickup grace period, which merged stacks also keep.
    for _ in 0..64 * 3 {
        app.update();
    }
    let world = app.world();
    let left: Vec<u8> = [first, second]
        .into_iter()
        .filter_map(|id| world.get::<DroppedItem>(id))
        .map(|item| item.stack().count)
        .collect();
    assert_eq!(left, [3]);
}

/// A local landing should finish the last partial sweep before the sleeping body
/// collapses its endpoints on the following fixed step.
#[test]
fn local_landing_keeps_the_final_interpolation_step() {
    let mut app = scene();
    let start = Vec3::new(2., 0.652, 2.);
    let id = spawn(&mut app, "stone", 1, start);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1.5 / 64.),
    ));
    app.update();
    let drop = app.world().get::<DroppedItem>(id).unwrap();
    assert!(drop.at_rest());
    let end = drop.position();
    assert!(end.y < start.y);
    assert_eq!(drop.interpolated_position(0.5), start.lerp(end, 0.5));
    app.update();
    let drop = app.world().get::<DroppedItem>(id).unwrap();
    assert_eq!(drop.interpolated_position(0.), end);
}
