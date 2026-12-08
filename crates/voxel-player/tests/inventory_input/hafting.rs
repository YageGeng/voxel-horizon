//! A fresh survival session with the shipped pack, from gathering a fallen branch to harvesting a log.
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::input::InputPlugin;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    Blocks, ContentFailure, GameState, Generator, KnappingRecipes,
    VoxelAssetsPlugin, WorldSeed,
};
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_physics::{Ray, VoxelCollider};
use voxel_player::{KnapCell, Knapping, Target, VoxelPlayerPlugin};
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, DroppedItem,
    DroppedItemPlugin, VoxelWorld,
};

use super::crafting::{RESULT, crafting_layout, grid};
use super::*;

/// The loose branch on the generated riverbank near spawn in seed 65.
const FALLEN_BRANCH: IVec3 = IVec3::new(-8, 50, 19);

/// Loads the shipped pack and a naturally generated forested riverbank near spawn.
fn survival_scene() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/../../assets", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        InputPlugin,
        TransformPlugin,
        VoxelAssetsPlugin,
        DroppedItemPlugin,
        VoxelPlayerPlugin,
    ))
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .init_resource::<ChunkMap>()
    .insert_resource(WorldSeed(65))
    .insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(100),
    ));
    app.finish();
    app.cleanup();
    let start = Instant::now();
    while *app.world().resource::<State<GameState>>().get() != GameState::InGame
    {
        app.update();
        assert!(
            app.world().get_resource::<ContentFailure>().is_none(),
            "shipped content failed to load: {:?}",
            app.world().get_resource::<ContentFailure>()
        );
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "content load timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // This one chunk contains two riverbank flints, a fallen branch and an oak trunk.
    let pos = ChunkPos(IVec3::new(-1, 1, 0));
    let terrain = app.world().resource::<Generator>().0.generate(pos);
    let chunk = app
        .world_mut()
        .spawn((ChunkEntity, ChunkCoord(pos), ChunkData(Arc::new(terrain))))
        .id();
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .insert(pos, chunk);
    common::place_player(&mut app, Vec3::new(-6.5, 50., 17.5));
    // Only the ECS window exists; no display, window backend or renderer is launched.
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions {
            grab_mode: CursorGrabMode::Locked,
            visible: false,
            ..default()
        },
    ));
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
    let centre = cell.as_vec3() + (bounds.min + bounds.max) / 2.;
    let direction =
        (centre - common::feet(app) - Vec3::Y * Player::EYE_HEIGHT).normalize();
    let world = app.world_mut();
    *world
        .query_filtered::<&mut Look, With<Player>>()
        .single_mut(world)
        .expect("one player in the loaded world") = Look {
        yaw: (-direction.x).atan2(-direction.z),
        pitch: direction.y.asin(),
    };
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
    let near = IVec3::new(-6, 49, 18);
    let far = IVec3::new(-6, 49, 19);
    let trunk = IVec3::new(-9, 50, 19);

    assert_eq!(*app.world().resource::<Inventory>(), Inventory::default());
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
    common::place_player(&mut app, Vec3::new(-4.5, 49., 17.5));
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
        app.world_mut().trigger(KnapCell(cell));
        for _ in 0..4 {
            app.update();
        }
    }
    assert!(matches!(app.world().resource::<Knapping>(), Knapping::Idle));
    assert_eq!(stack(&app, 2), Some(ItemStack::new(head, 1)));
    assert_eq!(stack(&app, Inventory::OFFHAND), None);

    tap(&mut app, KeyCode::KeyE);
    assert_eq!(crafting_layout(&mut app, 2), 4);
    for (slot, cell) in [(2, 0), (0, 2)] {
        click_slot(&mut app, slot, MouseButton::Left);
        click_at(&mut app, grid(cell, 2), MouseButton::Left);
    }
    click_at(&mut app, RESULT, MouseButton::Left);
    let crafted = app
        .world()
        .resource::<Inventory>()
        .carried
        .expect("hafting a knapped head and stick yields the axe");
    assert_eq!(crafted, ItemStack::new(common::item(&app, "flint_axe"), 1));
    assert_eq!(app.world().resource::<Inventory>().crafting, default());
    click_slot(&mut app, 0, MouseButton::Left);
    tap(&mut app, KeyCode::KeyE);
    tap(&mut app, KeyCode::Digit1);

    // At 10 Hz, one second is enough for the axe and well short of a bare hand's three.
    common::place_player(&mut app, Vec3::new(-6.5, 50., 18.5));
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
