//! Targeting, breaking and placing blocks.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_block::BlockId;
use voxel_player::Item;
use voxel_player::{
    Gesture, HandGesture, HotbarSelection, Inventory, Look, Player,
};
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

/// Delivers a physical mining button change before the next game frame.
fn left(app: &mut App, state: ButtonState) {
    app.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Left,
        state,
        window: Entity::PLACEHOLDER,
    });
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
    let item = common::item(app, name);
    assert!(
        app.world_mut()
            .resource_mut::<Inventory>()
            .collect_one(item)
    );
}

#[test]
fn mining_leaves_a_drop_before_automatic_pickup() {
    let mut app = common::player_app(true);
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    let previous_tick = app.world().resource_ref::<Inventory>().last_changed();
    // A tap and a partial attempt must leave both the floor and the inventory intact.
    let cell = IVec3::new(0, -1, 0);
    let original = block(&mut app, cell);
    click(&mut app, MouseButton::Left);
    assert_eq!(block(&mut app, cell), original);
    left(&mut app, ButtonState::Pressed);
    for _ in 0..60 {
        app.update();
    }
    left(&mut app, ButtonState::Released);
    app.update();
    left(&mut app, ButtonState::Pressed);
    for _ in 0..96 {
        app.update();
    }
    assert_eq!(block(&mut app, cell), original);
    app.update();
    left(&mut app, ButtonState::Released);
    app.update();
    assert_eq!(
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
    for _ in 0..80 {
        app.update();
    }
    let stack = app.world().resource::<Inventory>().stack(0).unwrap();
    assert_eq!((stack.item.id(), stack.count), (kind, 1));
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
    assert_eq!(gesture(&app), None, "a rejected placement does not gesture");
}

/// The hand gesture under way, if any.
fn gesture(app: &App) -> Option<Gesture> {
    let now = app.world().resource::<Time<Virtual>>().elapsed();
    app.world()
        .resource::<HandGesture>()
        .phase(now)
        .map(|(kind, _)| kind)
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
    assert_eq!(gesture(&app), Some(Gesture::Place), "placing gestures");
}

/// Like vanilla, a torch hangs on the side of the block it is placed against, pointing away,
/// and stands up on the top of the floor, even in the player's own cell.
#[test]
fn torches_hang_on_clicked_sides_and_stand_on_clicked_tops() {
    let mut app = common::player_app(true);
    equip(&mut app, "torch");
    equip(&mut app, "torch");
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
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    let hung = block(&mut app, IVec3::new(3, 1, 0)).expect("loaded");
    let stood = block(&mut app, IVec3::new(4, 0, 0)).expect("loaded");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(hung).name.path(), "torch");
    assert_eq!(
        [hung, stood].map(|id| registry.property(id, "facing")),
        [Some("east"), Some("up")]
    );
    assert!(app.world().resource::<Inventory>().stack(0).is_none());
}

/// Places the held kind against the east face of stone at (2,1,0) while the cell
/// in front, (3,1,0), holds `occupant` on a stone below; returns that cell afterwards.
fn place_into(occupant: &str, held: &str) -> (App, BlockId) {
    let mut app = common::player_app(true);
    equip(&mut app, held);
    let stone = common::id(&app, "stone");
    let occupant = common::id(&app, occupant);
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), stone)?;
            // Plants need a sturdy block below.
            w.set_block(IVec3::new(3, 0, 0), stone)?;
            w.set_block(IVec3::new(3, 1, 0), occupant)
        })
        .expect("system runs")
        .expect("edits apply");
    standing(&mut app, Vec3::new(5.5, 0.0, 0.5));
    // Leave (4,1,0) free so a direct hit on the occupant can also place against its east face.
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

/// A direct hit replaces each selectable ground cover in place using the clicked face.
#[test]
fn placement_replaces_the_targeted_plant() {
    for plant in [
        "short_grass",
        "tall_grass",
        "seed_grass",
        "fern",
        "poppy",
        "reed",
    ] {
        let (mut app, placed) = place_into(plant, "log");
        let registry = &app.world().resource::<voxel_assets::Blocks>().0;
        assert_eq!(registry.block_of(placed).name.path(), "log", "{plant}");
        assert_eq!(registry.property(placed, "axis"), Some("x"));
        assert_eq!(block(&mut app, IVec3::new(4, 1, 0)), Some(BlockId::AIR));
        assert!(app.world().resource::<Inventory>().stack(0).is_none());
    }
}

/// Foliage outside the replaceable tag remains in place and supports ordinary face placement.
#[test]
fn placement_against_leaves_keeps_the_foliage() {
    let (mut app, leaves) = place_into("leaves", "log");
    assert_eq!(leaves, common::id(&app, "leaves"));
    let adjacent = block(&mut app, IVec3::new(4, 1, 0)).unwrap();
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(adjacent).name.path(), "log");
    assert_eq!(registry.property(adjacent, "axis"), Some("x"));
    assert!(app.world().resource::<Inventory>().stack(0).is_none());
}

/// Replacing a plant still respects the player's body and consumes no item on rejection.
#[test]
fn replacing_a_plant_inside_the_player_is_rejected() {
    let mut app = common::player_app(true);
    let plant = common::id(&app, "tall_grass");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(IVec3::ZERO, plant)
        })
        .unwrap()
        .unwrap();
    equip(&mut app, "stone");
    standing(&mut app, Vec3::new(0.5, 0., 0.5));
    look(&mut app, 0., -1.5);
    app.update();
    assert_eq!(
        app.world()
            .resource::<voxel_player::Target>()
            .0
            .unwrap()
            .cell,
        IVec3::ZERO
    );
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::ZERO), Some(plant));
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        1
    );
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

/// A tool places nothing: the targeted cell stays air and the pickaxe stays in hand.
#[test]
fn pickaxe_does_not_place_blocks() {
    let mut app = common::player_app(true);
    equip(&mut app, "stone_pickaxe");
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
    let pick = common::item(&app, "stone_pickaxe");
    assert_eq!(
        app.world().resource::<Inventory>().stack(0),
        Some(voxel_player::ItemStack::new(pick, 1))
    );
}

/// A full bag leaves the mined item in the world until a slot becomes available.
#[test]
fn full_inventory_preserves_the_drop() {
    let mut app = common::player_app(true);
    let log = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("log")
        .unwrap();
    let mut inventory = app.world_mut().resource_mut::<Inventory>();
    for _ in 0..(Inventory::SLOTS * 64) {
        assert!(inventory.collect_one(Item::new(log, 64)));
    }
    assert!(!inventory.collect_one(Item::new(log, 64)));
    standing(&mut app, Vec3::new(0.5, 0., 0.5));
    look(&mut app, 0., -1.5);
    app.update();
    let previous_tick = app.world().resource_ref::<Inventory>().last_changed();
    left(&mut app, ButtonState::Pressed);
    for _ in 0..97 {
        app.update();
    }
    left(&mut app, ButtonState::Released);
    app.update();
    assert_eq!(block(&mut app, IVec3::NEG_Y), Some(BlockId::AIR));
    for _ in 0..64 {
        app.update();
    }
    assert_eq!(
        app.world().resource_ref::<Inventory>().last_changed(),
        previous_tick
    );
    for _ in 0..64 {
        app.world_mut()
            .resource_mut::<Inventory>()
            .slots
            .take_one(0);
    }
    for _ in 0..64 {
        app.update();
    }
    let stone = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("stone")
        .unwrap();
    assert_eq!(
        app.world().resource::<Inventory>().stack(0),
        Some(voxel_player::ItemStack::new(Item::new(stone, 64), 1))
    );
}

/// A caller selecting the first storage cell cannot equip or consume its stack.
#[test]
fn out_of_range_hotbar_selection_cannot_place_from_storage() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    common::swap_slots(&mut app.world_mut().resource_mut::<Inventory>(), 0, 9);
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

/// A partially accepted stack remains collectible and conserves items across retries.
#[test]
fn partially_collected_stack_keeps_the_remainder() {
    let mut app = common::player_app(true);
    let block = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("stone")
        .unwrap();
    let mut inventory = app.world_mut().resource_mut::<Inventory>();
    for _ in 0..Inventory::SLOTS {
        assert_eq!(
            inventory
                .slots
                .insert(voxel_player::ItemStack::new(Item::new(block, 64), 64)),
            0
        );
    }
    inventory.slots.take_one(0);
    standing(&mut app, Vec3::new(2.5, 0., 2.5));
    let drop = voxel_world::DroppedItem::new(
        voxel_player::ItemStack::new(Item::new(block, 64), 8),
        Vec3::new(2.5, 1., 2.5),
        Vec3::ZERO,
    )
    .unwrap();
    let id = drop.spawn(&mut app.world_mut().commands());
    for _ in 0..90 {
        app.update();
    }
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        64
    );
    assert_eq!(
        app.world()
            .get::<voxel_world::DroppedItem>(id)
            .unwrap()
            .stack()
            .count,
        7
    );
    for _ in 0..7 {
        app.world_mut()
            .resource_mut::<Inventory>()
            .slots
            .take_one(0);
    }
    for _ in 0..40 {
        app.update();
    }
    assert!(app.world().get::<voxel_world::DroppedItem>(id).is_none());
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        64
    );
}

/// Only the survival player's physical body collects items within reach.
#[test]
fn distant_and_spectator_drops_wait_for_the_player() {
    let mut app = common::player_app(true);
    let block = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("log")
        .unwrap();
    standing(&mut app, Vec3::new(2., 0., 2.));
    let distant = Vec3::new(15., 0.8, 15.);
    let id = voxel_world::DroppedItem::new(
        voxel_player::ItemStack::new(Item::new(block, 64), 3),
        distant,
        Vec3::ZERO,
    )
    .unwrap()
    .spawn(&mut app.world_mut().commands());
    for _ in 0..80 {
        app.update();
    }
    assert!(
        app.world()
            .get::<voxel_world::DroppedItem>(id)
            .unwrap()
            .ready()
    );
    app.world_mut()
        .insert_resource(voxel_player::CameraMode::Spectator);
    standing(&mut app, distant.with_y(0.));
    assert!(app.world().resource::<Inventory>().stack(0).is_none());
    app.world_mut()
        .insert_resource(voxel_player::CameraMode::Player);
    app.update();
    assert!(app.world().get::<voxel_world::DroppedItem>(id).is_none());
    assert_eq!(
        app.world().resource::<Inventory>().stack(0).unwrap().count,
        3
    );
}
