//! Single-chest world editing, streaming and instance ownership.
#[allow(
    dead_code,
    reason = "the streaming helpers are shared with other integration targets"
)]
mod common;

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use std::sync::Arc;
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_inventory::{
    Container, ContainerMenu, Item, ItemFilter, ItemStack, MenuSlot, QuickMove,
    Route, Section, SectionKind,
};
use voxel_state::GameState;
use voxel_world::{
    BlockEntityId, Chests, ChunkData, ChunkMap, DroppedItem, EditError,
    Generator, VoxelWorld,
};

/// Opens the currently loaded chest through the public world edit interface.
fn open(app: &mut App, cell: IVec3) -> Option<BlockEntityId> {
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.open_chest(cell)
        })
        .expect("world edit system can run in the test app")
}

/// Performs the same transactional write used by player interaction.
fn set(
    app: &mut App,
    cell: IVec3,
    state: BlockId,
) -> Result<BlockId, EditError> {
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, state)
        })
        .expect("world edit system can run in the test app")
}

/// Builds loaded stone chunks so a test can choose the only available escape route.
fn stone_chunks(positions: &[ChunkPos]) -> (App, BlockId, BlockId) {
    let mut app = App::new();
    let registry = common::registry_with_storage(true);
    let stone = registry.default_state(
        registry
            .block_by_name("stone")
            .expect("fixture includes stone"),
    );
    let chest = registry.default_state(
        registry
            .block_by_name("chest")
            .expect("fixture includes chest"),
    );
    app.insert_resource(Blocks(Arc::new(registry)))
        .init_resource::<Chests>()
        .init_resource::<ChunkMap>();
    for &pos in positions {
        let chunk = app
            .world_mut()
            .spawn(ChunkData(Arc::new(Chunk::Uniform(stone))))
            .id();
        app.world_mut()
            .resource_mut::<ChunkMap>()
            .0
            .insert(pos, chunk);
    }
    (app, stone, chest)
}

/// A chest keeps its inventory through rotations and obstruction, and spills each stack exactly once.
#[test]
fn chest_edits_preserve_or_release_each_stack_once() {
    let (mut app, stone, first) = stone_chunks(&[ChunkPos::default()]);
    let rotated = app
        .world()
        .resource::<Blocks>()
        .0
        .with_property(first, "facing", "east")
        .unwrap();
    let cell = IVec3::splat(5);
    set(&mut app, cell, first).unwrap();
    let id = open(&mut app, cell).unwrap();
    let adjacent = cell + IVec3::X;
    set(&mut app, adjacent, first).unwrap();
    let other = open(&mut app, adjacent).unwrap();
    let mut storage = app.world_mut().resource_mut::<Chests>();
    let bag = storage.get_mut(id).unwrap();
    for (block, count) in [(2, 17), (3, 64)] {
        assert_eq!(bag.insert(ItemStack::new(Item::new(block, 64), count)), 0);
    }
    set(&mut app, cell, rotated).unwrap();
    assert_eq!(open(&mut app, cell), Some(id));
    assert_eq!(set(&mut app, cell, stone), Err(EditError::Obstructed(cell)));
    assert_eq!(open(&mut app, cell), Some(id));
    assert_eq!(
        app.world()
            .resource::<Chests>()
            .get(other)
            .unwrap()
            .stack(0),
        None
    );
    assert_eq!(
        app.world().resource::<Chests>().get(id).unwrap().stack(1),
        Some(ItemStack::new(Item::new(3, 64), 64))
    );

    // No command flush separates these edits. The first spill already occupies the air cell.
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, BlockId::AIR).unwrap();
            assert_eq!(
                world.set_block(cell, stone),
                Err(EditError::Obstructed(cell))
            );
            assert_eq!(world.set_block(cell, BlockId::AIR), Ok(BlockId::AIR));
        })
        .unwrap();
    assert_eq!(open(&mut app, cell), None);
    set(&mut app, cell + IVec3::Y, BlockId::AIR).unwrap();
    set(&mut app, cell, first).unwrap();
    let new = open(&mut app, cell).unwrap();
    assert_ne!(new, id);
    assert!(app.world().resource::<Chests>().get(id).is_none());
    assert!(
        app.world()
            .resource::<Chests>()
            .get(new)
            .unwrap()
            .stack(0)
            .is_none()
    );
    let world = app.world_mut();
    let mut stacks: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .map(|d| (d.stack().item.id(), d.stack().count))
        .collect();
    stacks.sort_unstable();
    assert_eq!(stacks, [(2, 17), (3, 64)]);
}

/// Consecutive edits see the displaced spill in its new chunk before ECS command playback.
#[test]
fn deferred_spill_can_escape_across_a_chunk_boundary_only_once() {
    let (mut app, stone, chest) =
        stone_chunks(&[ChunkPos::default(), ChunkPos(IVec3::X)]);
    let cell = IVec3::new(Chunk::SIZE - 1, 5, 5);
    let escape = cell + IVec3::X;
    set(&mut app, escape, BlockId::AIR).unwrap();
    set(&mut app, cell, chest).unwrap();
    let id = open(&mut app, cell).unwrap();
    let stack = ItemStack::new(Item::new(2, 64), 17);
    assert_eq!(
        app.world_mut()
            .resource_mut::<Chests>()
            .get_mut(id)
            .unwrap()
            .insert(stack),
        0
    );
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, BlockId::AIR).unwrap();
            world.set_block(cell, stone).unwrap();
            assert_eq!(
                world.set_block(escape, stone),
                Err(EditError::Obstructed(escape))
            );
        })
        .unwrap();
    let world = app.world_mut();
    let item = world.query::<&DroppedItem>().single(world).unwrap();
    assert_eq!(item.stack(), stack);
    assert_eq!(item.position().floor().as_ivec3(), escape);
    assert!(item.position().x >= escape.x as f32 + 0.15);
}

/// Unloading a chunk preserves the contents and identity of its placed chests.
#[test]
fn chest_inventory_survives_a_chunk_round_trip() {
    let mut app =
        common::test_app_with_registry(1, common::registry_with_storage(true));
    let cell = IVec3::new(2, 51, -2);
    let spawn_height =
        app.world().resource::<Generator>().0.surface_height(0, 0) + 1;
    let eye = Vec3::new(0.5, spawn_height as f32 + 1.62, 0.5);
    common::move_anchor(&mut app, eye);
    let registry = &app.world().resource::<Blocks>().0;
    let chest =
        registry.default_state(registry.block_by_name("chest").unwrap());
    assert!(common::run_until(&mut app, 1000, |app| set(
        app, cell, chest
    )
    .is_ok()));
    let id = open(&mut app, cell).unwrap();
    assert!(
        app.world_mut()
            .resource_mut::<Chests>()
            .get_mut(id)
            .unwrap()
            .collect_one(Item::new(2, 64))
    );
    let pos = ChunkPos::from_world(cell).0;
    common::move_anchor(&mut app, eye + Vec3::X * 320.);
    assert!(common::run_until(&mut app, 1000, |app| !app
        .world()
        .resource::<ChunkMap>()
        .0
        .contains_key(&pos)));
    assert!(open(&mut app, cell).is_none());
    common::move_anchor(&mut app, eye);
    assert!(
        common::run_until(&mut app, 1000, |app| open(app, cell) == Some(id))
    );
    assert_eq!(
        app.world().resource::<Chests>().get(id).unwrap().stack(0),
        Some(ItemStack::new(Item::new(2, 64), 1))
    );
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Loading);
    app.update();
    assert!(app.world().resource::<Chests>().get(id).is_none());
}

/// A bag and a chest that shift-click into each other.
const BAG_AND_CHEST: &[Section] = &[
    Section {
        container: 0,
        cells: 0..36,
        moves: &[QuickMove::any(&[&[Route::from_start(1)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: 1,
        cells: 0..27,
        moves: &[QuickMove::any(&[&[Route::from_start(0)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
];

/// A pickaxe shift-clicked into a chest and back stays one whole item beside unrelated
/// stacks.
#[test]
fn pickaxe_round_trips_between_inventory_and_chest() {
    let (mut app, _, chest) = stone_chunks(&[ChunkPos::default()]);
    let items = {
        let blocks = &app.world().resource::<Blocks>().0;
        common::pickaxe_items(blocks, voxel_block::ItemDisplay::default())
    };
    let name = |text: &str| items.by_name(&text.parse().unwrap()).unwrap();
    let (pick, stone) = (name("stone_pickaxe"), name("stone"));
    let cell = IVec3::splat(5);
    set(&mut app, cell, chest).unwrap();
    let id = open(&mut app, cell).unwrap();
    let mut bag = Container::<36>::default();
    assert!(bag.collect_one(pick));
    assert_eq!(bag.insert(ItemStack::new(stone, 5)), 0);
    let mut chests = app.world_mut().resource_mut::<Chests>();
    let storage = chests.get_mut(id).unwrap();
    let mut carried = None;
    let mut menu = ContainerMenu::new(BAG_AND_CHEST, &mut carried)
        .with(&mut bag)
        .with(storage);
    let (in_bag, in_chest) = (
        MenuSlot {
            section: 0,
            index: 0,
        },
        MenuSlot {
            section: 1,
            index: 0,
        },
    );
    menu.quick_move(in_bag);
    assert_eq!(menu.stack(in_chest), Some(ItemStack::new(pick, 1)));
    menu.quick_move(in_chest);
    drop(menu);
    assert!((0..27).all(|slot| storage.stack(slot).is_none()));
    assert_eq!(bag.stack(0), Some(ItemStack::new(pick, 1)));
    assert_eq!(bag.stack(1), Some(ItemStack::new(stone, 5)));
}
