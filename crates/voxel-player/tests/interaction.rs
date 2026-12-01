//! Targeting, breaking and placing blocks.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_block::BlockId;
use voxel_player::{HotbarSelection, Inventory, Look, Player};
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld};

fn look(app: &mut App, yaw: f32, pitch: f32) {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&mut Look, With<Player>>();
    for mut l in q.iter_mut(world) {
        *l = Look { yaw, pitch };
    }
}

fn click(app: &mut App, button: MouseButton) {
    app.world_mut().write_message(MouseButtonInput {
        button,
        state: ButtonState::Pressed,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    app.world_mut().write_message(MouseButtonInput {
        button,
        state: ButtonState::Released,
        window: Entity::PLACEHOLDER,
    });
    app.update();
}

fn block(app: &mut App, cell: IVec3) -> Option<BlockId> {
    app.world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.block(cell))
        .expect("system runs")
}

fn standing(app: &mut App, feet: Vec3) {
    common::place_player(app, feet);
    for _ in 0..4 {
        app.update();
    }
}

/// Supplies one item of the requested kind for a placement attempt.
fn equip(app: &mut App, name: &str) {
    let block = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name(name)
        .expect("test registry contains the requested kind");
    assert!(
        app.world_mut()
            .resource_mut::<Inventory>()
            .collect_one(block)
    );
}

#[test]
fn breaking_sets_air() {
    let mut app = common::player_app(true);
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    let previous_tick = app.world().resource_ref::<Inventory>().last_changed();
    click(&mut app, MouseButton::Left);
    assert_ne!(
        app.world().resource_ref::<Inventory>().last_changed(),
        previous_tick
    );
    assert_eq!(block(&mut app, IVec3::new(0, -1, 0)), Some(BlockId::AIR));
    let kind = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("stone")
        .unwrap();
    let stack = app.world().resource::<Inventory>().stack(0).unwrap();
    assert_eq!((stack.block, stack.count), (kind, 1));
}

#[test]
fn placing_inside_player_is_rejected() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::ZERO), Some(BlockId::AIR));
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
}

#[test]
fn placing_log_on_east_face_sets_axis_x() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), stone)
        })
        .expect("system runs")
        .expect("edit applies");
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    // Yaw +90 degrees looks along -X, at the stone's east face.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    let placed = block(&mut app, IVec3::new(3, 1, 0)).expect("loaded");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(placed).name.to_string(), "horizon:log");
    assert_eq!(registry.property(placed, "axis"), Some("x"));
    assert!(app.world().resource::<Inventory>().stack(0).is_none());
}

/// Places the held kind against the east face of stone at (2,1,0) while the cell
/// in front, (3,1,0), holds `occupant`; returns that cell afterwards.
fn place_into(occupant: &str, held: &str) -> (App, BlockId) {
    let mut app = common::player_app(true);
    equip(&mut app, held);
    let stone = common::id(&app, "stone");
    let occupant = common::id(&app, occupant);
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), stone)?;
            w.set_block(IVec3::new(3, 1, 0), occupant)
        })
        .expect("system runs")
        .expect("edits apply");
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    // Yaw +90 degrees looks along -X, through (3,1,0) at the stone.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    let cell = block(&mut app, IVec3::new(3, 1, 0)).expect("loaded");
    (app, cell)
}

/// Blocks replace members of `horizon:replaceable`, such as water.
#[test]
fn placement_replaces_only_tagged_blocks() {
    let (app, cell) = place_into("water", "log");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(cell).name.to_string(), "horizon:log");
}

/// A non-solid block outside the tag is not replaced.
#[test]
fn untagged_non_solid_block_is_kept() {
    let (app, cell) = place_into("rail", "log");
    assert_eq!(cell, common::id(&app, "rail"));
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
}

/// A successful world call that writes the same state must not charge the held stack.
#[test]
fn identical_placement_keeps_the_item() {
    let (app, cell) = place_into("water", "water");
    assert_eq!(cell, common::id(&app, "water"));
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
}

/// A default placement can resolve back to the existing connected state after neighbor updates.
#[test]
fn identical_connected_placement_keeps_the_item() {
    let (app, cell) = place_into("vine", "vine");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.property(cell, "west"), Some("true"));
    assert_ne!(cell, common::id(&app, "vine"));
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
}

/// Targeting the outer face of the last loaded column cannot charge for an unavailable cell.
#[test]
fn unloaded_placement_keeps_the_item() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    let edge = IVec3::new(voxel_chunk::Chunk::SIZE - 1, 1, 0);
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(edge, stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(edge.x as f32 + 2.5, 0., 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.);
    app.update();
    app.update();
    assert_eq!(
        app.world()
            .resource::<voxel_player::Target>()
            .0
            .unwrap()
            .cell,
        edge
    );
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, edge + IVec3::X), None);
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
}

/// An empty survival hand cannot create a block even when the content pack defines a hotbar.
#[test]
fn empty_hand_cannot_place() {
    let mut app = common::player_app(true);
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(4.5, 0., 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(3, 1, 0)), Some(BlockId::AIR));
}

/// A full bag leaves the mined cell untouched and emits user-visible feedback.
#[test]
fn full_inventory_preserves_the_block() {
    let mut app = common::player_app(true);
    let log = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("log")
        .unwrap();
    let mut inventory = app.world_mut().resource_mut::<Inventory>();
    for _ in 0..(Inventory::SLOTS * 64) {
        assert!(inventory.collect_one(log));
    }
    assert!(!inventory.collect_one(log));
    standing(&mut app, Vec3::new(0.5, 0., 0.5));
    look(&mut app, 0., -1.5);
    app.update();
    let before = block(&mut app, IVec3::NEG_Y);
    let previous_tick = app.world().resource_ref::<Inventory>().last_changed();
    click(&mut app, MouseButton::Left);
    assert_eq!(block(&mut app, IVec3::NEG_Y), before);
    assert_eq!(
        app.world().resource_ref::<Inventory>().last_changed(),
        previous_tick
    );
    let world = app.world_mut();
    let notice = world
        .query::<(&Text, &ChildOf)>()
        .iter(world)
        .find(|(t, _)| t.as_str() == "Inventory full")
        .unwrap()
        .1
        .parent();
    assert_eq!(
        world.get::<Visibility>(notice),
        Some(&Visibility::Inherited)
    );
}

/// A caller selecting the first storage cell cannot equip or consume its stack.
#[test]
fn out_of_range_hotbar_selection_cannot_place_from_storage() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    app.world_mut().resource_mut::<Inventory>().transfer(
        0,
        9,
        voxel_player::TransferAmount::Stack,
    );
    let last = HotbarSelection::new(8).expect("last hotbar cell");
    app.world_mut().insert_resource(last);
    for index in [9, Inventory::SLOTS, usize::MAX] {
        assert!(HotbarSelection::new(index).is_none());
    }
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(IVec3::new(2, 1, 0), stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(3, 1, 0)), Some(BlockId::AIR));
    assert_eq!(
        app.world().resource::<Inventory>().stack(9).unwrap().count,
        1
    );
}
