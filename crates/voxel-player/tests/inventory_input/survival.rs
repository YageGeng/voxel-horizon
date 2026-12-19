//! A fresh survival session with the shipped pack, from bare hands to crafted tools.
use std::sync::Arc;

use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_core::WorldSeed;
use voxel_inventory::Container;
use voxel_player::Target;
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, DroppedItem, Generator,
    VoxelWorld,
};

use super::crafting::{RESULT, crafting_layout, grid};
use super::*;

/// TERRAIN_REVISION 14 clearing on seed 65, in the same chunk as the pine,
/// suitable for a workbench.
const CLEARING: IVec3 = IVec3::new(-29, 163, -91);

/// A late column, crossing its boundary and switching to classic must all
/// change the real hotbar and open panel without changing the underlying stack.
#[test]
fn viewer_biome_recolors_stable_slots_and_reuses_the_cached_image() {
    use voxel_chunk::{Biome, BiomeTile};
    use voxel_render::{ShaderOptions, ShaderProfile};
    let mut app = common::shipped::player_app(WorldSeed(65));
    common::load_floor(&mut app);
    app.insert_resource(ShaderProfile::High.options());
    common::place_player(&mut app, Vec3::new(2.5, common::FEET, 2.5));
    let grass = common::item(&app, "grass");
    let fixed = app
        .world()
        .resource::<voxel_assets::ItemIcons>()
        .get(grass)
        .unwrap()
        .clone();
    let stack = ItemStack::new(grass, 5);
    common::inventory_mut(&mut app).slots = [(0, stack)].into_iter().collect();
    // The retained pickup icon must follow exactly the same palette, even under the panel.
    app.world_mut()
        .write_message(voxel_player::Pickup::from((stack, 5)));
    app.update();
    let toast = |app: &mut App| {
        let world = app.world_mut();
        world
            .query::<(&Name, &ImageNode)>()
            .iter(world)
            .find(|(name, image)| {
                name.as_str() == "Pickup icon"
                    && image.color != Color::NONE
                    && image.image != Handle::default()
            })
            .expect("active pickup icon")
            .1
            .image
            .clone()
    };
    let image = |app: &mut App, label: &str| {
        let e = named(app, label).expect("inventory cell");
        let w = app.world();
        w.get::<Children>(e)
            .unwrap()
            .iter()
            .find_map(|child| {
                w.get::<ImageNode>(child).map(|node| node.image.clone())
            })
            .expect("stack image")
    };
    assert_eq!(image(&mut app, "Hotbar slot 1"), fixed);
    let cells = std::array::from_fn(|i| {
        if i % 32 < 4 {
            Biome::Savanna
        } else {
            Biome::RiverValley
        }
    });
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .set_biomes(IVec2::ZERO, Arc::new(BiomeTile { cells }));
    app.update();
    let dry = image(&mut app, "Hotbar slot 1");
    assert_ne!(dry, fixed);
    assert_eq!(toast(&mut app), dry);
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(image(&mut app, "Inventory slot 1"), dry);
    let stamp = common::inventory_ref(&app).last_changed();
    common::place_player(&mut app, Vec3::new(5.5, common::FEET, 2.5));
    app.update();
    let wet = image(&mut app, "Inventory slot 1");
    assert_ne!(wet, dry);
    assert_eq!(toast(&mut app), wet);
    assert_eq!(image(&mut app, "Hotbar slot 1"), wet);
    common::place_player(&mut app, Vec3::new(2.5, common::FEET, 2.5));
    app.update();
    assert_eq!(image(&mut app, "Inventory slot 1"), dry);
    app.insert_resource(ShaderOptions::classic());
    app.update();
    assert_eq!(image(&mut app, "Hotbar slot 1"), fixed);
    assert_eq!(image(&mut app, "Inventory slot 1"), fixed);
    assert_eq!(toast(&mut app), fixed);
    assert_eq!(common::inventory_ref(&app).last_changed(), stamp);
    assert_eq!(common::inventory(&app).stack(0), Some(stack));
}

/// Loads the shipped pack and a naturally generated woodland.
fn survival_scene() -> App {
    let mut app = common::shipped::player_app(WorldSeed(65));
    // The woodland chunk includes the clearing and a mature pine.
    let pos = ChunkPos(IVec3::new(-1, 5, -3));
    let terrain = app.world().resource::<Generator>().generate(pos);
    let chunk = app
        .world_mut()
        .spawn((ChunkEntity, ChunkCoord(pos), ChunkData(Arc::new(terrain))))
        .id();
    app.world_mut()
        .resource_mut::<ChunkMap>()
        .0
        .insert(pos, chunk);
    common::place_player(&mut app, Vec3::new(-28.5, 163., -88.5));
    app.update();
    app
}

/// Point the crosshair at a real selection box of the generated block.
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

/// Start without a tool, recipe inputs or a placed workstation. A generated pine
/// must supply its own boards and all four cells of the first workbench recipe.
#[test]
fn empty_hands_to_a_pine_workbench() {
    let mut app = survival_scene();
    assert_eq!(*common::inventory(&app), Inventory::default());
    let trunk = IVec3::new(-12, 163, -90);
    common::place_player(&mut app, Vec3::new(-11.5, 163., -92.5));
    app.update();
    face(&mut app, trunk);
    button(&mut app, MouseButton::Left, ButtonState::Pressed);
    // At ten frames per second the unarmed harvest takes three seconds.
    for _ in 0..31 {
        app.update();
    }
    button(&mut app, MouseButton::Left, ButtonState::Released);
    app.update();
    common::place_player(&mut app, Vec3::new(-11.5, 163., -90.5));
    for _ in 0..12 {
        app.update();
    }
    // Natural trunks now keep all six bark faces through pickup and crafting.
    let wood = ItemStack::new(common::item(&app, "pine_wood"), 1);
    let planks = ItemStack::new(common::item(&app, "pine_planks"), 4);
    let table = ItemStack::new(common::item(&app, "crafting_table"), 1);
    assert_eq!(stack(&app, 0), Some(wood));

    tap(&mut app, KeyCode::KeyE);
    assert_eq!(crafting_layout(&mut app, 2), 4);
    click_slot(&mut app, 0, MouseButton::Left);
    click_at(&mut app, grid(0, 2), MouseButton::Left);
    click_at(&mut app, RESULT, MouseButton::Left);
    assert_eq!(common::inventory(&app).carried, Some(planks));
    for cell in 0..4 {
        click_at(&mut app, grid(cell, 2), MouseButton::Right);
    }
    click_at(&mut app, RESULT, MouseButton::Left);
    assert_eq!(common::inventory(&app).carried, Some(table));
    assert_eq!(common::inventory(&app).crafting, Container::default());
    click_slot(&mut app, 0, MouseButton::Left);
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(stack(&app, 0), Some(table));
}

/// Craft sticks from planks, combine them with cobblestone at a workbench,
/// and harvest bark wood with the newly crafted axe at stone-tier speed.
#[test]
fn planks_supply_sticks_for_a_stone_axe() {
    let mut app = survival_scene();
    let wood = common::item(&app, "pine_wood");
    let trunk = IVec3::new(-12, 163, -90);
    assert_eq!(*common::inventory(&app), Inventory::default());
    let planks = ItemStack::new(common::item(&app, "pine_planks"), 2);
    assert_eq!(common::inventory_mut(&mut app).slots.insert(planks), 0);
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(crafting_layout(&mut app, 2), 4);
    click_slot(&mut app, 0, MouseButton::Left);
    for cell in [0, 2] {
        click_at(&mut app, grid(cell, 2), MouseButton::Right);
    }
    click_at(&mut app, RESULT, MouseButton::Left);
    let sticks = common::item(&app, "stick");
    assert_eq!(
        common::inventory(&app).carried,
        Some(ItemStack::new(sticks, 4))
    );
    click_slot(&mut app, 0, MouseButton::Left);
    tap(&mut app, KeyCode::KeyE);

    // Supply the workbench and the three pieces of stone of the axe head.
    let table = common::id(&app, "crafting_table");
    let cobble = common::item(&app, "cobblestone");
    assert_eq!(
        common::inventory_mut(&mut app)
            .slots
            .insert(ItemStack::new(cobble, 3)),
        0
    );
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            assert_eq!(world.view().block(CLEARING), Some(BlockId::AIR));
            world.set_block(CLEARING, table).unwrap();
        })
        .unwrap();
    common::place_player(&mut app, Vec3::new(-28.5, 163., -88.5));
    app.update();
    face(&mut app, CLEARING);
    click(&mut app, MouseButton::Right);
    assert_eq!(crafting_layout(&mut app, 3), 9);
    for (slot, cells) in [(1, &[0, 1, 3][..]), (0, &[4, 7][..])] {
        click_slot(&mut app, slot, MouseButton::Left);
        for &cell in cells {
            click_at(&mut app, grid(cell, 3), MouseButton::Right);
        }
    }
    // Store the two spare sticks before taking the finished axe.
    click_slot(&mut app, 2, MouseButton::Left);
    assert_eq!(stack(&app, 2), Some(ItemStack::new(sticks, 2)));
    click_at(&mut app, RESULT, MouseButton::Left);
    let crafted = common::inventory(&app)
        .carried
        .expect("stone axe from the workbench");
    assert_eq!(crafted, ItemStack::new(common::item(&app, "stone_axe"), 1));
    assert_eq!(common::inventory(&app).crafting, default());
    click_slot(&mut app, 0, MouseButton::Left);
    tap(&mut app, KeyCode::KeyE);
    tap(&mut app, KeyCode::Digit1);

    // At 10 Hz, one second is enough for the axe and well short of a bare hand's three.
    common::place_player(&mut app, Vec3::new(-11.5, 163., -92.5));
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
            .any(|drop| drop.stack() == ItemStack::new(wood, 1))
    );
}
