//! A survival session with the shipped pack, from picking up flint to harvesting a log.
use std::time::{Duration, Instant};

use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::input::InputPlugin;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    ContentFailure, GameState, KnappingRecipes, VoxelAssetsPlugin,
};
use voxel_block::BlockId;
use voxel_player::{
    KnapCell, Knapping, StarterItems, Target, VoxelPlayerPlugin,
};
use voxel_world::{ChunkMap, DroppedItem, DroppedItemPlugin, VoxelWorld};

use super::crafting::{RESULT, crafting_layout, grid};
use super::*;

/// Loads the same content as the game, with a fixed floor and simulated window input.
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
    .insert_resource(StarterItems(vec!["horizon:stick".into()]))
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
    common::load_floor(&mut app);
    common::place_player(&mut app, Vec3::new(2.5, 0., 4.5));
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

/// Looks along -Z at the slope from the player's eyes to a prepared target.
fn aim(app: &mut App, pitch: f32) {
    let world = app.world_mut();
    *world
        .query_filtered::<&mut Look, With<Player>>()
        .single_mut(world)
        .expect("one player in the loaded world") = Look { yaw: 0., pitch };
    app.update();
}

/// Two flints from the ground make an axe head, which the player hafts in their own 2×2
/// grid and uses to chop a log at stone-axe speed while spending exactly one durability.
#[test]
fn picked_flint_becomes_an_axe_that_harvests_a_log() {
    let mut app = survival_scene();
    let flint = common::item(&app, "flint");
    let head = common::item(&app, "flint_axe_head");
    let log = common::item(&app, "log");
    let near = IVec3::new(2, 0, 2);
    let far = IVec3::new(2, 0, 1);
    let trunk = IVec3::new(2, 1, 0);
    let stone = common::id(&app, "flint");
    let wood = common::id(&app, "log");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(near, stone).unwrap();
            world.set_block(far, stone).unwrap();
            world.set_block(trunk, wood).unwrap();
        })
        .unwrap();

    // The stick occupies slot zero. Pick one flint for each hand using F in between.
    tap(&mut app, KeyCode::Digit2);
    for (cell, slope) in [(near, -0.65), (far, -0.47)] {
        aim(&mut app, slope);
        assert_eq!(
            app.world().resource::<Target>().0.map(|hit| hit.cell),
            Some(cell)
        );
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
    aim(&mut app, 1.2);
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
    aim(&mut app, 0.);
    assert_eq!(
        app.world().resource::<Target>().0.map(|hit| hit.cell),
        Some(trunk)
    );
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
