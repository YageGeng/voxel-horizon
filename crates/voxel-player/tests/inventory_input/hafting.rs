//! A fresh survival session with the shipped pack, from gathering a fallen branch to harvesting a log.
use std::sync::Arc;

use voxel_assets::{Blocks, KnappingRecipes};
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_physics::{Ray, VoxelCollider};
use voxel_player::{KnapCell, Knapping, Target};
use voxel_state::WorldSeed;
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, DroppedItem, Generator,
    VoxelWorld,
};

use super::crafting::{RESULT, crafting_layout, grid};
use super::*;

/// The loose branch on the generated regional hillside in seed 65.
const FALLEN_BRANCH: IVec3 = IVec3::new(108, 163, -499);

/// Loads the shipped pack and a naturally generated woodland.
fn survival_scene() -> App {
    let mut app = common::shipped::player_app(WorldSeed(65));
    // This one chunk contains two flints, a fallen branch and a tree trunk.
    let pos = ChunkPos(IVec3::new(3, 5, -16));
    let terrain = app.world().resource::<Generator>().generate(pos);
    let chunk = app
        .world_mut()
        .spawn((ChunkEntity, ChunkCoord(pos), ChunkData(Arc::new(terrain))))
        .id();
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .insert(pos, chunk);
    common::place_player(&mut app, Vec3::new(108.5, 163., -497.5));
    app.update();
    app
}

/// Points the crosshair at a real selection box of the target block, including thin twigs.
fn face(app: &mut App, cell: IVec3) {
    let state = app
        .world_mut()
        .run_system_once(move |world: VoxelReader<'_, '_>| world.block(cell))
        .expect("read the generated target")
        .expect("target chunk is loaded");
    let bounds = app
        .world()
        .resource::<Blocks>()
        .0
        .state(state)
        .selection
        .first()
        .expect("target has a selection box");
    common::look_at(app, cell.as_vec3() + (bounds.min + bounds.max) / 2.);
    app.update();
    assert_eq!(
        app.world().resource::<Target>().0.map(|hit| hit.cell),
        Some(cell)
    );
}

/// Empty hands gather a stick and two flints from generated terrain, craft an axe and
/// fell a trunk at stone-axe speed while spending exactly one durability.
#[test]
fn gathered_branch_and_flint_become_an_axe_that_harvests_a_log() {
    let mut app = survival_scene();
    let flint = common::item(&app, "flint");
    let head = common::item(&app, "flint_axe_head");
    let log = common::item(&app, "log");
    let near = IVec3::new(115, 166, -490);
    let far = IVec3::new(117, 166, -489);
    // The revision-four habitat lattice moved this stand of generated trees.
    let trunk = IVec3::new(112, 165, -496);

    assert_eq!(*common::inventory(&app), Inventory::default());
    // Looking between the prongs must still let the player target the ground underneath.
    let gap = Ray {
        origin: FALLEN_BRANCH.as_vec3() + Vec3::new(5.5 / 16., 1., 9.5 / 16.),
        dir: Vec3::NEG_Y,
    };
    let hit = app
        .world_mut()
        .run_system_once(move |world: VoxelReader<'_, '_>| {
            VoxelCollider::new(&world.view()).raycast(gap, Target::REACH)
        })
        .unwrap();
    assert_eq!(hit.map(|hit| hit.cell), Some(FALLEN_BRANCH - IVec3::Y));
    face(&mut app, FALLEN_BRANCH);
    click(&mut app, MouseButton::Right);
    assert_eq!(
        stack(&app, 0),
        Some(ItemStack::new(common::item(&app, "stick"), 1))
    );
    assert_eq!(
        app.world_mut()
            .run_system_once(
                |world: VoxelReader<'_, '_>| world.block(FALLEN_BRANCH)
            )
            .unwrap(),
        Some(BlockId::AIR)
    );

    // Approach the two flints on this slope from above.
    common::place_player(&mut app, near.as_vec3() + Vec3::new(0.5, 0., 0.5));
    app.update();
    // Keep the gathered stick in slot zero and pick up one flint for each hand.
    tap(&mut app, KeyCode::Digit2);
    for cell in [near, far] {
        face(&mut app, cell);
        click(&mut app, MouseButton::Right);
        assert_eq!(stack(&app, 1), Some(ItemStack::new(flint, 1)));
        if cell == near {
            tap(&mut app, KeyCode::KeyF);
        }
    }
    assert_eq!(
        stack(&app, Inventory::OFFHAND),
        Some(ItemStack::new(flint, 1))
    );

    // Select the shipped axe recipe by its output, independently of the other recipes' order.
    // Look above the new tree canopy to open the air-only knapping action.
    common::place_player(&mut app, Vec3::new(115.5, 185., -489.5));
    let world = app.world_mut();
    *world
        .query_filtered::<&mut Look, With<Player>>()
        .single_mut(world)
        .unwrap() = Look {
        yaw: 0.,
        pitch: 1.2,
    };
    app.update();
    click(&mut app, MouseButton::Right);
    let (recipe, pattern) = app
        .world()
        .resource::<KnappingRecipes>()
        .0
        .iter()
        .enumerate()
        .find(|(_, recipe)| recipe.result.item == head)
        .map(|(index, recipe)| (index, recipe.pattern))
        .expect("shipped axe head recipe");
    common::press(&mut app, &format!("Knapping recipe {recipe}"));
    app.update();
    for cell in (0..100).filter(|&cell| !pattern.keeps(cell)) {
        app.world_mut().trigger(KnapCell::Click(cell));
        for _ in 0..4 {
            app.update();
        }
    }
    assert!(matches!(
        common::local_component::<Knapping>(&app),
        Knapping::Idle
    ));
    assert_eq!(stack(&app, 2), Some(ItemStack::new(head, 1)));
    assert_eq!(stack(&app, Inventory::OFFHAND), None);

    tap(&mut app, KeyCode::KeyE);
    assert_eq!(crafting_layout(&mut app, 2), 4);
    for (slot, cell) in [(2, 0), (0, 2)] {
        click_slot(&mut app, slot, MouseButton::Left);
        click_at(&mut app, grid(cell, 2), MouseButton::Left);
    }
    click_at(&mut app, RESULT, MouseButton::Left);
    let crafted = common::inventory(&app)
        .carried
        .expect("hafting a knapped head and stick yields the axe");
    assert_eq!(crafted, ItemStack::new(common::item(&app, "flint_axe"), 1));
    assert_eq!(common::inventory(&app).crafting, default());
    click_slot(&mut app, 0, MouseButton::Left);
    tap(&mut app, KeyCode::KeyE);
    tap(&mut app, KeyCode::Digit1);

    // At 10 Hz, one second is enough for the axe and well short of a bare hand's three.
    common::place_player(&mut app, Vec3::new(112.5, 164., -494.5));
    app.update();
    face(&mut app, trunk);
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    for _ in 0..10 {
        app.update();
    }
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    assert_eq!(
        app.world_mut()
            .run_system_once(
                move |world: VoxelReader<'_, '_>| world.block(trunk)
            )
            .unwrap(),
        Some(BlockId::AIR)
    );
    let worn = stack(&app, 0).expect("the axe remains in the main hand");
    assert_eq!((worn.item, worn.components.damage), (crafted.item, 1));
    let world = app.world_mut();
    assert!(
        world
            .query::<&DroppedItem>()
            .iter(world)
            .any(|drop| drop.stack() == ItemStack::new(log, 1))
    );
}

/// Breaking the ground below a branch releases exactly one ordinary crafting stick.
#[test]
fn unsupported_fallen_branch_drops_one_stick() {
    let mut app = survival_scene();
    let branch = common::id(&app, "fallen_branch");
    let stick = ItemStack::new(common::item(&app, "stick"), 1);
    let world = app.world_mut();
    world
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(terrain.view().block(FALLEN_BRANCH), Some(branch));
            terrain
                .set_block(FALLEN_BRANCH - IVec3::Y, BlockId::AIR)
                .unwrap();
        })
        .unwrap();
    assert_eq!(
        world
            .run_system_once(
                |terrain: VoxelReader<'_, '_>| terrain.block(FALLEN_BRANCH)
            )
            .unwrap(),
        Some(BlockId::AIR)
    );
    assert_eq!(
        world.query::<&DroppedItem>().single(world).unwrap().stack(),
        stick
    );
}
