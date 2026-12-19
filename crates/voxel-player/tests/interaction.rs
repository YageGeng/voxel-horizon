//! Targeting, breaking and placing blocks.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_block::BlockId;
use voxel_player::{BlockCommitted, Item};
use voxel_player::{
    Gesture, Hand, HandGesture, HotbarSelection, Inventory, ItemStack, Look,
    Player, Target,
};
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld};

use common::{FEET, GROUND};

/// Record only edits the standalone interaction path actually committed.
#[derive(Default, Resource)]
struct Confirmations(Vec<BlockCommitted>);

impl Confirmations {
    /// Observe the same presentation signal as the audio plugin without requiring a device.
    fn observe(event: On<'_, '_, BlockCommitted>, mut log: ResMut<'_, Self>) {
        log.0.push(*event);
    }
}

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
    standing(&mut app, Vec3::new(0.5, FEET, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    let previous_tick = common::inventory_ref(&app).last_changed();
    // A tap and a partial attempt must leave both the floor and the inventory intact.
    let cell = IVec3::new(0, GROUND - 1, 0);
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
    assert_eq!(
        block(&mut app, IVec3::new(0, GROUND - 1, 0)),
        Some(BlockId::AIR)
    );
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
    standing(&mut app, Vec3::new(0.5, FEET, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(
        block(&mut app, IVec3::new(0, GROUND, 0)),
        Some(BlockId::AIR)
    );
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

/// A player at (4.5, GROUND, 0.5) holding `main` in the selected slot and `off` in the off hand,
/// facing the east face of `target` at (2, GROUND + 1, 0).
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
            w.set_block(IVec3::new(2, GROUND + 1, 0), target)
        })
        .expect("system runs")
        .expect("edit applies");
    standing(&mut app, Vec3::new(4.5, FEET, 0.5));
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
    assert_eq!(block_name(&mut app, IVec3::new(3, GROUND + 1, 0)), "torch");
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
    assert_eq!(block_name(&mut app, IVec3::new(3, GROUND + 1, 0)), "log");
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
    standing(&mut app, Vec3::new(0.5, FEET, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(
        block(&mut app, IVec3::new(0, GROUND, 0)),
        Some(BlockId::AIR)
    );
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(Inventory::OFFHAND).map(|s| s.count), Some(2));
    assert_eq!(bag.stack(0).map(|s| s.count), Some(1));
}

/// Using a block comes first, whatever either hand holds.
#[test]
fn chest_opens_regardless_of_hands() {
    let mut app = holding(("log", 2), ("torch", 2), "test_chest");
    click(&mut app, MouseButton::Right);
    assert_eq!(
        block(&mut app, IVec3::new(3, GROUND + 1, 0)),
        Some(BlockId::AIR)
    );
    let bag = common::inventory(&app);
    assert_eq!(bag.stack(0).map(|s| s.count), Some(2));
    assert_eq!(bag.stack(Inventory::OFFHAND).map(|s| s.count), Some(2));
    assert_eq!(gesture(&app), Some((Gesture::Interact, Hand::Main)));
}

/// A real side click must use the hit's local height rather than always placing the lower half.
#[test]
fn slab_side_click_tracks_the_hit_half() {
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    common::load_floor(&mut app);
    let target = IVec3::new(2, GROUND + 1, 2);
    let cell = target + IVec3::X;
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(target, stone).unwrap();
        })
        .unwrap();
    standing(&mut app, Vec3::new(5.5, FEET, 2.5));
    for (y, half) in [(0.76, "top"), (0.24, "bottom")] {
        equip(&mut app, "stone_slab");
        common::look_at(&mut app, target.as_vec3() + Vec3::new(1., y, 0.5));
        app.update();
        let hit = app.world().resource::<Target>().0.unwrap();
        assert_eq!(hit.face, voxel_block::Face::East);
        assert!((hit.point.y - target.y as f32 - y).abs() < 0.001);
        click(&mut app, MouseButton::Right);
        let id = block(&mut app, cell).expect("loaded");
        let blocks = &app.world().resource::<voxel_assets::Blocks>().0;
        assert_eq!(blocks.property(id, "half"), Some(half));
        assert!(common::inventory(&app).stack(0).is_none());
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, BlockId::AIR).unwrap();
            })
            .unwrap();
    }
}

/// Axis selection follows the model's contacted end.
#[test]
fn placing_log_on_east_face_sets_axis_x() {
    let mut app = common::player_app(true);
    equip(&mut app, "log");
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, GROUND + 1, 0), stone)
        })
        .expect("system runs")
        .expect("edit applies");
    standing(&mut app, Vec3::new(4.5, FEET, 0.5));
    // Yaw +90 degrees looks along -X, at the stone's east face.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    let placed = block(&mut app, IVec3::new(3, GROUND + 1, 0)).expect("loaded");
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
            w.set_block(IVec3::new(2, GROUND + 1, 0), stone)
        })
        .expect("system runs")
        .expect("edit applies");
    standing(&mut app, Vec3::new(4.5, FEET, 0.5));
    // Yaw +90 degrees looks along -X, at the stone's east face.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    let hung = block(&mut app, IVec3::new(3, GROUND + 1, 0)).expect("loaded");
    let stood = block(&mut app, IVec3::new(4, GROUND, 0)).expect("loaded");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(hung).name.path(), "torch");
    assert_eq!(
        [hung, stood].map(|id| registry.property(id, "facing")),
        [Some("east"), Some("up")]
    );
    assert!(common::inventory(&app).stack(0).is_none());
}

/// Places the held kind against the east face of stone at (2, GROUND + 1, 0) while the cell
/// in front, (3, GROUND + 1, 0), holds `occupant` on a stone below; returns that cell afterwards.
fn place_into(occupant: &str, held: &str) -> (App, BlockId) {
    let mut app = common::player_app(true);
    equip(&mut app, held);
    let stone = common::id(&app, "stone");
    let occupant = common::id(&app, occupant);
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, GROUND + 1, 0), stone)?;
            // Plants need a sturdy block below.
            w.set_block(IVec3::new(3, GROUND, 0), stone)?;
            w.set_block(IVec3::new(3, GROUND + 1, 0), occupant)
        })
        .expect("system runs")
        .expect("edits apply");
    standing(&mut app, Vec3::new(5.5, FEET, 0.5));
    // Leave (4, GROUND + 1, 0) free so a direct hit on the occupant can also place against its east face.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    let cell = block(&mut app, IVec3::new(3, GROUND + 1, 0)).expect("loaded");
    (app, cell)
}

/// A legacy pack's replaceable-water tag cannot grant a log the ability to displace water.
#[test]
fn waterlogging_requires_a_marker_even_with_the_legacy_replaceable_tag() {
    let (app, cell) = place_into("water", "log");
    assert_eq!(cell, common::id(&app, "water"));
    assert_eq!(
        common::inventory(&app).stack(0),
        Some(ItemStack::new(common::item(&app, "log"), 1))
    );
}

/// Exercise the complete right-click path through non-selectable water. Unmarked
/// solids, side-mounted blocks and land plants leave both planes and the stack untouched.
#[test]
fn only_marked_species_can_be_placed_in_a_water_cell() {
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    // Rejected attempts, including the repeat, must not announce a placement.
    app.init_resource::<Confirmations>()
        .add_observer(Confirmations::observe);
    common::load_floor(&mut app);
    standing(&mut app, Vec3::new(5.5, FEET, 2.5));
    let cell = IVec3::new(3, GROUND, 2);
    let water = app
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .state_by_name("water[level=3]")
        .unwrap();
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, water).unwrap();
        })
        .unwrap();
    common::look_at(&mut app, cell.as_vec3() + Vec3::new(0.5, 0., 0.5));
    app.update();
    assert_eq!(
        app.world().resource::<Target>().0.unwrap().cell,
        cell - IVec3::Y
    );
    for name in [
        "stone",
        "oak_wood",
        "stone_slab",
        "oak_fence",
        "torch",
        "fern",
        "veloren_flora/pinkflower",
        "veloren_flora/seagrass",
    ] {
        let held = common::item(&app, name);
        let stack = ItemStack::new(held, 2);
        common::inventory_mut(&mut app).slots =
            [(0, stack)].into_iter().collect();
        click(&mut app, MouseButton::Right);
        let cover = app
            .world_mut()
            .run_system_once(move |world: VoxelReader<'_, '_>| {
                world.view().overlay(cell)
            })
            .unwrap();
        assert_eq!(block(&mut app, cell), Some(water));
        if name.ends_with("/seagrass") {
            let planted = app
                .world()
                .resource::<voxel_assets::Blocks>()
                .0
                .state_by_name("veloren_flora[source_sprite=Seagrass]")
                .unwrap();
            assert_eq!(cover, Some(planted));
            click(&mut app, MouseButton::Right);
            assert_eq!(
                app.world().resource::<Confirmations>().0,
                [BlockCommitted::Place {
                    cell,
                    state: planted
                },]
            );
            assert_eq!(
                common::inventory(&app).stack(0),
                Some(ItemStack::new(held, 1))
            );
        } else {
            assert!(cover.is_none(), "{name}");
            assert_eq!(common::inventory(&app).stack(0), Some(stack), "{name}");
        }
    }
}

/// Aim through the lower part of a real seagrass specimen towards its supporting floor.
fn submerged_seagrass() -> (App, IVec3, BlockId, BlockId) {
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    common::load_floor(&mut app);
    standing(&mut app, Vec3::new(5.5, FEET, 2.5));
    let cell = IVec3::new(3, GROUND, 2);
    let blocks = &app.world().resource::<voxel_assets::Blocks>().0;
    let water = blocks
        .state_by_name("water[level=3]")
        .expect("flowing water");
    let plant = blocks
        .state_by_name("veloren_flora[source_sprite=Seagrass]")
        .expect("shipped seagrass");
    let sand = common::id(&app, "sand");
    app.world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            // Sand gives the next ray a target with a measurable, non-zero mining time.
            terrain.set_block(cell - IVec3::Y, sand).expect("sand bed");
            terrain.set_block(cell, water).expect("water column");
            terrain.plant_overlay(cell, plant).expect("submerged plant");
        })
        .expect("install underwater fixture");
    common::look_at(&mut app, Vec3::new(3.5, FEET + 0.2, 2.5));
    app.update();
    (app, cell, water, plant)
}

/// Picking must stop at the submerged plant, then reach the intact floor after one harvest.
#[test]
fn submerged_plant_is_picked_and_mined_without_draining_its_cell() {
    use voxel_world::DroppedItem;
    // The water host remains present, but only the harvested plant makes a sound.
    let (mut app, cell, water, plant) = submerged_seagrass();
    app.init_resource::<Confirmations>()
        .add_observer(Confirmations::observe);
    let floor = cell - IVec3::Y;
    let sand = common::id(&app, "sand");
    let item = common::item(&app, "veloren_flora/seagrass");
    let hit = app.world().resource::<Target>().0.expect("plant in reach");
    assert_eq!(hit.cell, cell);
    assert!(hit.point.y > FEET);
    click(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<Confirmations>().0,
        [BlockCommitted::Break { cell, state: plant },]
    );
    assert_eq!(app.world().resource::<Target>().0.unwrap().cell, floor);
    assert_eq!(block(&mut app, cell), Some(water));
    assert_eq!(block(&mut app, floor), Some(sand));
    let world = app.world_mut();
    let cover = world
        .run_system_once(move |r: VoxelReader<'_, '_>| r.view().overlay(cell))
        .unwrap();
    assert_eq!(cover, None);
    let drop = world
        .query::<&DroppedItem>()
        .single(world)
        .expect("one drop");
    assert_eq!(drop.stack(), ItemStack::new(item, 1));
}

/// A held press follows the next visible shape using that target's own break time.
#[test]
fn submerged_harvest_follows_the_next_target_while_held() {
    let (mut app, cell, water, _) = submerged_seagrass();
    let floor = cell - IVec3::Y;
    let sand = common::id(&app, "sand");
    left(&mut app, ButtonState::Pressed);
    app.update();
    // Drawing happens after the edit. This frame must not outline a freshly removed specimen.
    assert_ne!(
        app.world().resource::<Target>().0.map(|hit| hit.cell),
        Some(cell)
    );
    app.update();
    assert_eq!(app.world().resource::<Target>().0.unwrap().cell, floor);
    assert_eq!(block(&mut app, floor), Some(sand));
    for _ in 0..10 {
        app.update();
    }
    left(&mut app, ButtonState::Released);
    app.update();
    assert_eq!(block(&mut app, floor), Some(BlockId::AIR));
    assert_eq!(block(&mut app, cell), Some(water));
}

/// A network client sends the species as the expected state and waits for the server's removal.
#[test]
fn submerged_mining_intents_name_the_plant_and_leave_the_mirror_untouched() {
    use voxel_player::RemoteBlockAction;
    let (mut app, cell, water, plant) = submerged_seagrass();
    // Sending requests alone is silent until a server receipt arrives.
    app.init_resource::<Confirmations>()
        .add_observer(Confirmations::observe);
    app.insert_resource(voxel_world::RemoteWorld);
    click(&mut app, MouseButton::Left);
    assert!(app.world().resource::<Confirmations>().0.is_empty());
    let actions: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<RemoteBlockAction>>()
        .drain()
        .collect();
    assert!(
        matches!(
            actions.as_slice(),
            [
                RemoteBlockAction::StartMining { cell: start, expected: first, slot: 0 },
                RemoteBlockAction::FinishMining { cell: end, expected: last },
            ] if *start == cell && *end == cell && *first == plant && *last == plant
        ),
        "{actions:?}"
    );
    assert_eq!(block(&mut app, cell), Some(water));
    let cover = app
        .world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.view().overlay(cell))
        .unwrap();
    assert_eq!(cover, Some(plant));
}

/// A direct hit replaces each selectable ground cover in place using the clicked face.
#[test]
fn placement_replaces_the_targeted_plant() {
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    common::load_floor(&mut app);
    let cell = IVec3::new(3, GROUND + 1, 0);
    let behind = cell - IVec3::X;
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(behind, stone)?;
            world.set_block(cell - IVec3::Y, stone)
        })
        .unwrap()
        .unwrap();
    let feet = Vec3::new(5.5, FEET, 0.5);
    standing(&mut app, feet);
    // Aim low enough to enter even a three-voxel grass tuft through the east face.
    let aim = cell.as_vec3() + Vec3::new(0.5, 0.08, 0.5)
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
        equip(&mut app, "oak_log");
        if plant == "meadow_clover" {
            // The level ray passes above the clover and reaches the backstop.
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
        assert_eq!(registry.block_of(placed).name.path(), "oak_log", "{plant}");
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
    let adjacent = block(&mut app, IVec3::new(4, GROUND + 1, 0)).unwrap();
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
            world.set_block(IVec3::new(0, GROUND, 0), plant)
        })
        .unwrap()
        .unwrap();
    equip(&mut app, "stone");
    standing(&mut app, Vec3::new(0.5, FEET, 0.5));
    look(&mut app, 0., -1.5);
    app.update();
    assert_eq!(
        app.world()
            .resource::<voxel_player::Target>()
            .0
            .unwrap()
            .cell,
        IVec3::new(0, GROUND, 0)
    );
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::new(0, GROUND, 0)), Some(plant));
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
    let edge = IVec3::new(voxel_chunk::Chunk::SIZE - 1, GROUND + 1, 0);
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(edge, stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(edge.x as f32 + 2.5, FEET, 0.5));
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
            w.set_block(IVec3::new(2, GROUND + 1, 0), stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(4.5, FEET, 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(
        block(&mut app, IVec3::new(3, GROUND + 1, 0)),
        Some(BlockId::AIR)
    );
}

/// A tool places nothing: the targeted cell stays air and the pickaxe stays in hand.
#[test]
fn pickaxe_does_not_place_blocks() {
    let mut app = common::player_app(true);
    equip(&mut app, "stone_pickaxe");
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, GROUND + 1, 0), stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(4.5, FEET, 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(
        block(&mut app, IVec3::new(3, GROUND + 1, 0)),
        Some(BlockId::AIR)
    );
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
    standing(&mut app, Vec3::new(0.5, FEET, 0.5));
    look(&mut app, 0., -1.5);
    app.update();
    let previous_tick = common::inventory_ref(&app).last_changed();
    left(&mut app, ButtonState::Pressed);
    for _ in 0..97 {
        app.update();
    }
    left(&mut app, ButtonState::Released);
    app.update();
    assert_eq!(
        block(&mut app, IVec3::new(0, GROUND - 1, 0)),
        Some(BlockId::AIR)
    );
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
            world.set_block(IVec3::new(2, GROUND + 1, 0), stone)
        })
        .unwrap()
        .unwrap();
    standing(&mut app, Vec3::new(4.5, FEET, 0.5));
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(
        block(&mut app, IVec3::new(3, GROUND + 1, 0)),
        Some(BlockId::AIR)
    );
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
    standing(&mut app, Vec3::new(2.5, FEET, 2.5));
    let drop = voxel_world::DroppedItem::new(
        voxel_player::ItemStack::new(Item::new(block, 64), 8),
        Vec3::new(2.5, FEET + 1., 2.5),
        Vec3::ZERO,
    )
    .unwrap();
    let id = drop.spawn(&mut app.world_mut().commands());
    // A partial transfer and repeated retries against a full bag display only the fitted amount.
    let mut received = Vec::new();
    for _ in 0..90 {
        app.update();
        received.extend(
            app.world_mut()
                .resource_mut::<Messages<voxel_player::Pickup>>()
                .drain()
                .map(|p| p.count),
        );
    }
    assert_eq!(received, [1]);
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
        received.extend(
            app.world_mut()
                .resource_mut::<Messages<voxel_player::Pickup>>()
                .drain()
                .map(|p| p.count),
        );
    }
    assert_eq!(received, [1, 7]);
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
    standing(&mut app, Vec3::new(2.5, FEET, 2.5));
    let id = voxel_world::DroppedItem::new(
        voxel_player::ItemStack::new(stone, 1),
        Vec3::new(2.5, FEET + 1., 2.5),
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
    standing(&mut app, Vec3::new(2., FEET, 2.));
    let distant = Vec3::new(15., FEET + 0.8, 15.);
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
    standing(&mut app, distant.with_y(FEET));
    assert!(common::inventory(&app).stack(0).is_none());
    app.world_mut()
        .insert_resource(voxel_player::CameraMode::Player);
    // Pickup is simulated at the next fixed tick, independently of frame rate.
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        voxel_core::DayTime::TICK,
    ));
    app.update();
    assert!(app.world().get::<voxel_world::DroppedItem>(id).is_none());
    assert_eq!(common::inventory(&app).stack(0).unwrap().count, 3);
}

/// Real mouse input emits remote intents while preserving both chunk and inventory state.
#[test]
fn mirrored_interactions_wait_for_confirmation() {
    use voxel_player::RemoteBlockAction;
    let mut app = holding(("log", 2), ("torch", 1), "stone");
    let cell = IVec3::new(2, GROUND + 1, 0);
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

/// Test the same selection query used by client targeting and server reach checks.
/// A low plant must not steal a ray from the wall, and tall tips own the root.
#[test]
fn plant_selection_matches_the_visible_specimen() {
    use voxel_physics::{Ray, VoxelCollider};
    let mut app = common::shipped::player_app(voxel_core::WorldSeed(65));
    common::load_floor(&mut app);
    app.world_mut()
        .run_system_once(|mut world: VoxelWorld<'_, '_>| {
            let id = |name| {
                world.registry().default_state(
                    world.registry().block_by_name(name).unwrap(),
                )
            };
            let family = id("veloren_flora");
            let stone = id("stone");
            let grass = world
                .registry()
                .with_property(family, "source_sprite", "ShortGrass")
                .unwrap();
            let sun = world
                .registry()
                .with_property(family, "source_sprite", "Sunflower")
                .unwrap();
            let root = IVec3::new(0, GROUND, 0);
            let wall = root + IVec3::Z;
            world.set_block(wall, stone).unwrap();
            world.set_block(wall + IVec3::Y, stone).unwrap();
            for (plant, height, target) in [
                (grass, 0.8, wall),
                (sun, 1.15, root),
                (sun, 1.35, wall + IVec3::Y),
            ] {
                world.set_block(root, plant).unwrap();
                let view = world.view();
                let ray = Ray {
                    origin: Vec3::new(0.5, FEET + height, -1.),
                    dir: Vec3::Z,
                };
                let hit = VoxelCollider::new(&view)
                    .raycast(ray, 4.)
                    .expect("plant or wall");
                assert_eq!(hit.cell, target, "height {height}");
            }
        })
        .unwrap();
}
