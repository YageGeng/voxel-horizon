//! Targeting, breaking and placing blocks.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_block::BlockId;
use voxel_player::Item;
use voxel_player::{
    Gesture, Hand, HandGesture, HotbarSelection, Inventory, ItemStack, Look,
    Player, Target,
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
    assert!(common::inventory_mut(app).collect_one(item));
}

#[test]
fn mining_leaves_a_drop_before_automatic_pickup() {
    let mut app = common::player_app(true);
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    let previous_tick = common::inventory_ref(&app).last_changed();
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
    assert_eq!(common::inventory_ref(&app).last_changed(), previous_tick);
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
    let stack = common::inventory(&app).stack(0).unwrap();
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
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 1);
    assert_eq!(gesture(&app), None, "a rejected placement does not gesture");
}

/// The hand gesture under way and the hand making it, if any.
fn gesture(app: &App) -> Option<(Gesture, Hand)> {
    let now = app.world().resource::<Time<Virtual>>().elapsed();
    common::local_component::<HandGesture>(app)
        .phase(now)
        .map(|(kind, hand, _)| (kind, hand))
}

/// A player at (4.5, 0, 0.5) holding `main` in the selected slot and `off` in the off hand,
/// facing the east face of `target` at (2, 1, 0).
fn holding(main: (&str, u8), off: (&str, u8), target: &str) -> App {
    let mut app = common::player_app(true);
    let stack = |app: &App, (name, count): (&str, u8)| {
        ItemStack::new(common::item(app, name), count)
    };
    let (main, off) = (stack(&app, main), stack(&app, off));
    common::inventory_mut(&mut app).slots =
        [(0, main), (Inventory::OFFHAND, off)].into_iter().collect();
    let target = common::id(&app, target);
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), target)
        })
        .expect("system runs")
        .expect("edit applies");
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    // Yaw +90 degrees looks along -X, at the target's east face.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    app
}

/// The name of the block in `cell`.
fn block_name(app: &mut App, cell: IVec3) -> String {
    let id = block(app, cell).expect("loaded");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    registry.block_of(id).name.path().to_string()
}

/// With a tool in the main hand, right-click places the off hand's torch, with the left hand.
#[test]
fn offhand_torch_places_when_main_hand_has_a_tool() {
    let mut app = holding(("stone_pickaxe", 1), ("torch", 2), "stone");
    click(&mut app, MouseButton::Right);
    assert_eq!(block_name(&mut app, IVec3::new(3, 1, 0)), "torch");
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(Inventory::OFFHAND).map(|s| s.count), Some(1));
    assert_eq!(bag.stack(0).map(|s| s.count), Some(1), "the pickaxe stays");
    assert_eq!(gesture(&app), Some((Gesture::Place, Hand::Off)));
}

/// A placeable main-hand block wins over the off hand.
#[test]
fn main_hand_block_wins_over_offhand() {
    let mut app = holding(("log", 2), ("torch", 2), "stone");
    click(&mut app, MouseButton::Right);
    assert_eq!(block_name(&mut app, IVec3::new(3, 1, 0)), "log");
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(0).map(|s| s.count), Some(1));
    assert_eq!(bag.stack(Inventory::OFFHAND).map(|s| s.count), Some(2));
    assert_eq!(gesture(&app), Some((Gesture::Place, Hand::Main)));
}

/// A main-hand block that cannot be placed does not hand the click to the off hand.
#[test]
fn failed_main_placement_does_not_fall_back() {
    let mut app = common::player_app(true);
    let log = common::item(&app, "log");
    let torch = common::item(&app, "torch");
    common::inventory_mut(&mut app).slots = [
        (0, ItemStack::new(log, 1)),
        (Inventory::OFFHAND, ItemStack::new(torch, 2)),
    ]
    .into_iter()
    .collect();
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::ZERO), Some(BlockId::AIR));
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(Inventory::OFFHAND).map(|s| s.count), Some(2));
    assert_eq!(bag.stack(0).map(|s| s.count), Some(1));
}

/// Using a block comes first, whatever either hand holds.
#[test]
fn chest_opens_regardless_of_hands() {
    let mut app = holding(("log", 2), ("torch", 2), "test_chest");
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(3, 1, 0)), Some(BlockId::AIR));
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(0).map(|s| s.count), Some(2));
    assert_eq!(bag.stack(Inventory::OFFHAND).map(|s| s.count), Some(2));
    assert_eq!(gesture(&app), Some((Gesture::Interact, Hand::Main)));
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
    assert!(common::inventory(&app).stack(0).is_none());
    assert_eq!(
        gesture(&app),
        Some((Gesture::Place, Hand::Main)),
        "placing gestures"
    );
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
    assert!(common::inventory(&app).stack(0).is_none());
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
    let mut app = common::shipped::player_app(voxel_state::WorldSeed(65));
    common::load_floor(&mut app);
    let cell = IVec3::new(3, 1, 0);
    let behind = cell - IVec3::X;
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(behind, stone)?;
            world.set_block(cell - IVec3::Y, stone)
        })
        .unwrap()
        .unwrap();
    let feet = Vec3::new(5.5, 0., 0.5);
    standing(&mut app, feet);
    // Aim through the east face of even the lowest plant, one quarter block above its base.
    let aim = cell.as_vec3() + Vec3::new(0.5, 0.25, 0.5)
        - (feet + Vec3::Y * Player::EYE_HEIGHT);
    let pitch = aim.y.atan2(-aim.x);
    for plant in common::GROUND_COVER {
        let id = common::id(&app, plant);
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, id)
            })
            .unwrap()
            .unwrap();
        equip(&mut app, "log");
        if plant == "meadow_clover" {
            // The level ray passes above the real half-height model and reaches the backstop.
            look(&mut app, std::f32::consts::FRAC_PI_2, 0.);
            app.update();
            assert_eq!(
                app.world().resource::<Target>().0.unwrap().cell,
                behind
            );
        }
        look(&mut app, std::f32::consts::FRAC_PI_2, pitch);
        app.update();
        assert_eq!(
            app.world().resource::<Target>().0.unwrap().cell,
            cell,
            "{plant}"
        );
        click(&mut app, MouseButton::Right);
        let placed = block(&mut app, cell).unwrap();
        let registry = &app.world().resource::<voxel_assets::Blocks>().0;
        assert_eq!(registry.block_of(placed).name.path(), "log", "{plant}");
        assert_eq!(registry.property(placed, "axis"), Some("x"));
        assert_eq!(block(&mut app, cell + IVec3::X), Some(BlockId::AIR));
        assert!(common::inventory(&app).stack(0).is_none());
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
    assert!(common::inventory(&app).stack(0).is_none());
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
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 1);
}

/// A non-solid block outside the tag is not replaced.
#[test]
fn untagged_non_solid_block_is_kept() {
    let (app, cell) = place_into("rail", "log");
    assert_eq!(cell, common::id(&app, "rail"));
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 1);
}

/// A successful world call that writes the same state must not charge the held stack.
#[test]
fn identical_placement_keeps_the_item() {
    let (app, cell) = place_into("water", "water");
    assert_eq!(cell, common::id(&app, "water"));
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 1);
}

/// A default placement can resolve back to the existing connected state after neighbor updates.
#[test]
fn identical_connected_placement_keeps_the_item() {
    let (app, cell) = place_into("vine", "vine");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.property(cell, "west"), Some("true"));
    assert_ne!(cell, common::id(&app, "vine"));
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 1);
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
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 1);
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
        common::inventory(&app).stack(0),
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
    let mut inventory = common::inventory_mut(&mut app);
    for _ in 0..(Inventory::OFFHAND * 64) {
        assert!(inventory.collect_one(Item::new(log, 64)));
    }
    assert!(!inventory.collect_one(Item::new(log, 64)));
    standing(&mut app, Vec3::new(0.5, 0., 0.5));
    look(&mut app, 0., -1.5);
    app.update();
    let previous_tick = common::inventory_ref(&app).last_changed();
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
    assert_eq!(common::inventory_ref(&app).last_changed(), previous_tick);
    for _ in 0..64 {
        common::inventory_mut(&mut app).slots.take_one(0);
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
        common::inventory(&app).stack(0),
        Some(voxel_player::ItemStack::new(Item::new(stone, 64), 1))
    );
}

/// A caller selecting the first storage cell cannot equip or consume its stack.
#[test]
fn out_of_range_hotbar_selection_cannot_place_from_storage() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    common::swap_slots(&mut common::inventory_mut(&mut app), 0, 9);
    let last = HotbarSelection::new(8).expect("last hotbar cell");
    *common::local_component_mut::<HotbarSelection>(&mut app) = last;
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
    assert_eq!(common::inventory(&app).stack(9).unwrap().count, 1);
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
    let mut inventory = common::inventory_mut(&mut app);
    for _ in 0..Inventory::OFFHAND {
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
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 64);
    assert_eq!(
        app.world()
            .get::<voxel_world::DroppedItem>(id)
            .unwrap()
            .stack()
            .count,
        7
    );
    for _ in 0..7 {
        common::inventory_mut(&mut app).slots.take_one(0);
    }
    for _ in 0..40 {
        app.update();
    }
    assert!(app.world().get::<voxel_world::DroppedItem>(id).is_none());
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 64);
}

/// A full bag leaves a drop on the ground even when the off hand holds the same item.
#[test]
fn pickup_skips_the_offhand() {
    let mut app = common::player_app(true);
    let stone = common::item(&app, "stone");
    let log = common::item(&app, "log");
    common::inventory_mut(&mut app).slots = (0..Inventory::OFFHAND)
        .map(|cell| (cell, voxel_player::ItemStack::new(log, 64)))
        .chain([(Inventory::OFFHAND, voxel_player::ItemStack::new(stone, 1))])
        .collect();
    standing(&mut app, Vec3::new(2.5, 0., 2.5));
    let id = voxel_world::DroppedItem::new(
        voxel_player::ItemStack::new(stone, 1),
        Vec3::new(2.5, 1., 2.5),
        Vec3::ZERO,
    )
    .unwrap()
    .spawn(&mut app.world_mut().commands());
    for _ in 0..90 {
        app.update();
    }
    assert!(app.world().get::<voxel_world::DroppedItem>(id).is_some());
    assert_eq!(
        common::inventory(&app).stack(Inventory::OFFHAND),
        Some(voxel_player::ItemStack::new(stone, 1))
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
    assert!(common::inventory(&app).stack(0).is_none());
    app.world_mut()
        .insert_resource(voxel_player::CameraMode::Player);
    app.update();
    assert!(app.world().get::<voxel_world::DroppedItem>(id).is_none());
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 3);
}

/// Pitch from the eyes at (4.5, 0, 0.5) down onto the stone lying at (2, 0, 0).
const AT_THE_STONE: f32 = -0.656;
/// Pitch from the same eyes down onto the top of the floor cell (2, -1, 0).
const AT_THE_FLOOR: f32 = -0.68;

/// A player at (4.5, 0, 0.5) facing west, holding `stacks` (slot and stack), with a `stone`
/// lying on the floor at (2, 0, 0) if given, looking `pitch` down.
fn stone_scene(
    stacks: &[(usize, &str, u8)],
    stone: Option<&str>,
    pitch: f32,
) -> App {
    let mut app = common::player_app(true);
    let stacks: Vec<_> = stacks
        .iter()
        .map(|&(slot, name, count)| {
            (slot, ItemStack::new(common::item(&app, name), count))
        })
        .collect();
    common::inventory_mut(&mut app).slots = stacks.into_iter().collect();
    if let Some(stone) = stone {
        let stone = common::id(&app, stone);
        app.world_mut()
            .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
                w.set_block(IVec3::new(2, 0, 0), stone)
            })
            .expect("system runs")
            .expect("the floor holds the stone");
    }
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, pitch);
    app.update();
    app
}

/// Holds Shift down, as a player does to set a stone on the ground.
fn hold_shift(app: &mut App) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::ShiftLeft);
}

/// How many of `name` the bag holds.
fn count(app: &App, name: &str) -> u32 {
    let item = common::item(app, name);
    let bag = common::inventory(app);
    (0..Inventory::SLOTS)
        .filter_map(|slot| bag.stack(slot))
        .filter(|stack| stack.item == item)
        .map(|stack| u32::from(stack.count))
        .sum()
}

/// Right-clicking a stone on the ground puts it straight into the bag.
#[test]
fn right_click_picks_up_a_stone() {
    let mut app = stone_scene(&[], Some("rock"), AT_THE_STONE);
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(2, 0, 0)), Some(BlockId::AIR));
    assert_eq!(count(&app, "rock"), 1);
    assert_eq!(gesture(&app), Some((Gesture::Interact, Hand::Main)));
}

/// Picking up comes before either hand places anything.
#[test]
fn pickup_beats_placing() {
    let mut app = stone_scene(
        &[(0, "stone_pickaxe", 1), (Inventory::OFFHAND, "torch", 2)],
        Some("rock"),
        AT_THE_STONE,
    );
    click(&mut app, MouseButton::Right);
    assert_eq!(count(&app, "rock"), 1);
    assert_eq!(count(&app, "torch"), 2);
}

/// With no room in the bag the stone stays, and the click places nothing either.
#[test]
fn full_bag_pickup_does_nothing() {
    let mut app = stone_scene(&[], Some("rock"), AT_THE_STONE);
    let log = common::item(&app, "log");
    common::inventory_mut(&mut app).slots = (0..Inventory::OFFHAND)
        .map(|slot| (slot, ItemStack::new(log, 64)))
        .collect();
    let before = common::inventory(&app).clone();
    click(&mut app, MouseButton::Right);
    let rock = common::id(&app, "rock");
    assert_eq!(block(&mut app, IVec3::new(2, 0, 0)), Some(rock));
    assert_eq!(*common::inventory(&app), before);
    for cell in [IVec3::new(3, 0, 0), IVec3::new(2, 1, 0)] {
        assert_eq!(block(&mut app, cell), Some(BlockId::AIR), "{cell}");
    }
}

/// Shift held over a stone still picks it up rather than setting another down.
#[test]
fn shift_click_on_a_stone_picks_it_up() {
    let mut app = stone_scene(&[(0, "flint", 3)], Some("rock"), AT_THE_STONE);
    hold_shift(&mut app);
    click(&mut app, MouseButton::Right);
    assert_eq!(count(&app, "rock"), 1);
    assert_eq!(count(&app, "flint"), 3);
}

/// Shift and a right click set a stone on the top of the floor.
#[test]
fn shift_right_click_places_a_stone_on_top() {
    let mut app = stone_scene(&[(0, "rock", 2)], None, AT_THE_FLOOR);
    hold_shift(&mut app);
    click(&mut app, MouseButton::Right);
    let rock = common::id(&app, "rock");
    assert_eq!(block(&mut app, IVec3::new(2, 0, 0)), Some(rock));
    assert_eq!(count(&app, "rock"), 1);
}

/// Without Shift a held stone stays in the hand.
#[test]
fn plain_right_click_does_not_place_stones() {
    let mut app = stone_scene(&[(0, "rock", 2)], None, AT_THE_FLOOR);
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(2, 0, 0)), Some(BlockId::AIR));
    assert_eq!(count(&app, "rock"), 2);
}

/// A stone goes only on the top of a block: against the side of a block, even with solid
/// ground under the cell beside it, it stays in the hand.
#[test]
fn stones_only_go_on_top_faces() {
    let mut app =
        stone_scene(&[(0, "rock", 2)], Some("dirt"), AT_THE_STONE + 0.03);
    hold_shift(&mut app);
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(3, 0, 0)), Some(BlockId::AIR));
    assert_eq!(block(&mut app, IVec3::new(2, 1, 0)), Some(BlockId::AIR));
    assert_eq!(count(&app, "rock"), 2);
}

/// Shift-clicking a flower cannot spend the main-hand stone; a placeable off hand still acts.
#[test]
fn a_replaceable_plant_is_not_a_stone_support() {
    for offhand in [false, true] {
        let mut stacks = vec![(0, "rock", 2)];
        if offhand {
            stacks.push((Inventory::OFFHAND, "log", 1));
        }
        let cell = IVec3::new(2, 0, 0);
        let mut app = stone_scene(&stacks, Some("poppy"), AT_THE_STONE + 0.03);
        let hit = app.world().resource::<voxel_player::Target>().0.unwrap();
        assert_eq!((hit.cell, hit.face), (cell, voxel_block::Face::East));
        hold_shift(&mut app);
        click(&mut app, MouseButton::Right);
        assert_eq!(count(&app, "rock"), 2);
        let placed = block(&mut app, cell).unwrap();
        let blocks = &app.world().resource::<voxel_assets::Blocks>().0;
        assert_eq!(
            blocks.block_of(placed).name.path(),
            if offhand { "log" } else { "poppy" }
        );
    }
}

/// A left click knocks a stone loose into a drop, which the player then picks up.
#[test]
fn left_click_knocks_a_stone_loose() {
    let mut app = stone_scene(&[], Some("rock"), AT_THE_STONE);
    click(&mut app, MouseButton::Left);
    assert_eq!(block(&mut app, IVec3::new(2, 0, 0)), Some(BlockId::AIR));
    standing(&mut app, Vec3::new(2.5, 0.0, 1.5));
    for _ in 0..80 {
        app.update();
    }
    assert_eq!(count(&app, "rock"), 1);
}

/// A stone whose ground is dug away falls as a drop instead of hanging in the air.
#[test]
fn stones_fall_with_their_ground() {
    let mut app = stone_scene(&[], Some("dirt"), AT_THE_STONE);
    let rock = common::id(&app, "rock");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), rock)?;
            w.set_block(IVec3::new(2, 0, 0), BlockId::AIR)
        })
        .expect("system runs")
        .expect("edits apply");
    app.update();
    assert_eq!(block(&mut app, IVec3::new(2, 1, 0)), Some(BlockId::AIR));
    let item = common::item(&app, "rock");
    let world = app.world_mut();
    assert!(
        world
            .query::<&voxel_world::DroppedItem>()
            .iter(world)
            .any(|drop| drop.stack().item == item),
        "the stone dropped"
    );
}

/// Real mouse input emits remote intents while preserving both chunk and inventory state.
#[test]
fn mirrored_interactions_wait_for_confirmation() {
    use voxel_player::RemoteBlockAction;
    let mut app = holding(("log", 2), ("torch", 1), "stone");
    let cell = IVec3::new(2, 1, 0);
    let original = block(&mut app, cell).expect("stone");
    app.insert_resource(voxel_world::RemoteWorld);
    click(&mut app, MouseButton::Right);
    let actions: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<RemoteBlockAction>>()
        .drain()
        .collect();
    assert!(
        matches!(actions.as_slice(), [RemoteBlockAction::PlaceBlock { hit, .. }] if hit.cell == cell)
    );
    assert_eq!(gesture(&app), Some((Gesture::Interact, Hand::Main)));
    assert_eq!(block(&mut app, cell + IVec3::X), Some(BlockId::AIR));
    assert_eq!(common::inventory(&app).stack(0).expect("held").count, 2);

    click(&mut app, MouseButton::Left);
    let actions: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<RemoteBlockAction>>()
        .drain()
        .collect();
    assert!(
        matches!(actions.as_slice(), [RemoteBlockAction::StartMining {cell: start, ..}, RemoteBlockAction::CancelMining] if *start == cell)
    );
    left(&mut app, ButtonState::Pressed);
    let mut finished = 0;
    for _ in 0..115 {
        app.update();
        for action in app
            .world_mut()
            .resource_mut::<Messages<RemoteBlockAction>>()
            .drain()
        {
            if matches!(action, RemoteBlockAction::FinishMining {cell: at, expected} if at == cell && expected == original)
            {
                finished += 1;
            }
        }
    }
    assert_eq!(finished, 1);
    assert_eq!(block(&mut app, cell), Some(original));
}
