//! Furnaces burn on the world's clock while their chunk is loaded, show their fire in their
//! block's state and spill their stacks when broken.
#[allow(
    dead_code,
    reason = "the streaming helpers are shared with other integration targets"
)]
mod common;

use std::time::Duration;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use voxel_assets::{Blocks, Recipes};
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_inventory::{
    Furnace, FurnaceTimers, Ingredient, ItemStack, RecipeBook, Smelting,
};
use voxel_world::{
    BlockEntityId, DroppedItem, Furnaces, ReadVoxels, VoxelReader, VoxelWorld,
};

const CELL: IVec3 = IVec3::new(5, 60, 5);

/// A streaming world around a furnace at [`CELL`] holding one dirt that smelts to glass in
/// 200 ticks over one stone that burns 300, with the clock at four game ticks a frame.
fn scene() -> (App, BlockId, BlockEntityId) {
    let mut app =
        common::test_app_with_registry(1, common::registry_with_storage(true));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(200),
    ));
    let [dirt, stone, glass] =
        ["dirt", "stone", "glass"].map(|name| common::item(&app, name));
    app.insert_resource(Recipes(
        RecipeBook::default()
            .with_smelting([Smelting::new(Ingredient::from(dirt), glass, 200)
                .expect("fixture smelting")])
            .with_fuels([(stone.id(), 300)]),
    ));
    let origin = ChunkPos(IVec3::new(0, 1, 0));
    assert!(
        common::run_until(&mut app, 5000, |app| app
            .world()
            .resource::<voxel_world::ChunkMap>()
            .0
            .contains_key(&origin)
            && block(app, CELL).is_some()),
        "the furnace's chunk never loaded"
    );
    let registry = &app.world().resource::<Blocks>().0;
    let furnace = registry
        .default_state(registry.block_by_name("furnace").expect("furnace"));
    let id = app
        .world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(CELL, furnace).expect("the furnace fits");
            w.open_furnace(CELL)
        })
        .expect("edit runs")
        .expect("the furnace opens");
    app.world_mut()
        .resource_mut::<Furnaces>()
        .get_mut(id)
        .expect("placed furnace")
        .slots = [
        (Furnace::INGREDIENT, ItemStack::new(dirt, 1)),
        (Furnace::FUEL, ItemStack::new(stone, 1)),
    ]
    .into_iter()
    .collect();
    (app, furnace, id)
}

/// The block at `cell`, `None` while unloaded.
fn block(app: &mut App, cell: IVec3) -> Option<BlockId> {
    app.world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.block(cell))
        .expect("reader runs")
}

/// The furnace's timers.
fn timers(app: &App, id: BlockEntityId) -> FurnaceTimers {
    app.world()
        .resource::<Furnaces>()
        .get(id)
        .expect("standing furnace")
        .timers
}

/// The stone lights the furnace, whose block turns lit and glows; the dirt cooks to glass,
/// and the block goes out with the fuel. Far away, with the chunk unloaded, nothing burns.
#[test]
fn a_furnace_burns_while_loaded_and_shows_its_fire() {
    let (mut app, unlit, id) = scene();
    let registry = std::sync::Arc::clone(&app.world().resource::<Blocks>().0);
    let lit = registry.furnace_lit(unlit, true).expect("a furnace state");
    assert!(
        common::run_until(&mut app, 50, |app| block(app, CELL) == Some(lit)),
        "the furnace never lit"
    );
    assert_eq!(registry.emissions().level(lit), 13);

    common::move_anchor(&mut app, Vec3::new(0., 60., 4000.));
    assert!(
        common::run_until(&mut app, 5000, |app| block(app, CELL).is_none()),
        "the furnace's chunk never unloaded"
    );
    let frozen = timers(&app, id);
    assert!(
        frozen.lit_time_remaining > 0,
        "the furnace was still burning"
    );
    for _ in 0..20 {
        app.update();
    }
    assert_eq!(timers(&app, id), frozen, "an unloaded furnace burned");
    common::move_anchor(&mut app, Vec3::ZERO);
    assert!(
        common::run_until(&mut app, 5000, |app| block(app, CELL).is_some()),
        "the furnace's chunk never came back"
    );

    let glass = common::item(&app, "glass");
    assert!(
        common::run_until(&mut app, 200, |app| block(app, CELL) == Some(unlit)),
        "the furnace never went out"
    );
    let furnace = app.world().resource::<Furnaces>().get(id).expect("furnace");
    assert_eq!(
        furnace.slots.stack(Furnace::RESULT),
        Some(ItemStack::new(glass, 1))
    );
    assert_eq!(furnace.slots.stack(Furnace::INGREDIENT), None);
    assert_eq!(furnace.slots.stack(Furnace::FUEL), None);
}

/// Breaking the furnace drops each of its stacks once and forgets the furnace; a furnace
/// lighting at the same time does not keep it standing.
#[test]
fn breaking_a_furnace_spills_its_stacks() {
    let (mut app, _, id) = scene();
    app.update();
    assert!(timers(&app, id).lit_time_remaining > 0, "the furnace lit");
    app.world_mut()
        .run_system_once(|mut w: VoxelWorld<'_, '_>| {
            w.set_block(CELL, BlockId::AIR)
        })
        .expect("edit runs")
        .expect("the furnace breaks");
    app.update();
    assert!(app.world().resource::<Furnaces>().get(id).is_none());
    let world = app.world_mut();
    let mut ground: Vec<_> = world
        .query::<&DroppedItem>()
        .iter(world)
        .map(|drop| drop.stack())
        .collect();
    ground.sort_unstable_by_key(|stack| stack.item.id());
    let dirt = common::item(&app, "dirt");
    // The furnace took the stone to light.
    assert_eq!(ground, [ItemStack::new(dirt, 1)]);
}
