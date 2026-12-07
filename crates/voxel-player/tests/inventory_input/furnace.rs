//! A furnace opened by right-clicking it: shift-clicks sort the player's stacks by kind, and
//! its flame and arrow show the furnace's state.
use super::chest::click_at;
use super::*;
use voxel_inventory::{Furnace, FurnaceTimers, ItemStack};
use voxel_world::{BlockEntityId, Furnaces, VoxelWorld};

const CELL: IVec3 = IVec3::new(2, 1, 1);

/// A furnace at [`CELL`], opened by a right click, over a bag holding `bag`; its slots are
/// laid out in a row right of the bag.
fn furnace(bag: &[(usize, ItemStack)]) -> App {
    let mut app = common::player_app(true);
    app.world_mut().spawn((
        Window::default(),
        PrimaryWindow,
        CursorOptions {
            grab_mode: CursorGrabMode::Locked,
            visible: false,
            ..default()
        },
    ));
    common::place_player(&mut app, Vec3::new(2.5, 0., 4.5));
    app.world_mut().resource_mut::<Inventory>().slots =
        bag.iter().copied().collect();
    let furnace = common::id(&app, "furnace");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(CELL, furnace)
        })
        .expect("world editing system runs")
        .expect("the furnace fits the loaded air cell");
    app.update();
    for state in [ButtonState::Pressed, ButtonState::Released] {
        button(&mut app, MouseButton::Right, state);
        app.update();
    }
    layout(&mut app);
    let world = app.world_mut();
    for (slot, mut node, mut transform) in world
        .query::<(&InventorySlot, &mut ComputedNode, &mut UiGlobalTransform)>()
        .iter_mut(world)
    {
        if let Some(index) = slot.block_index() {
            node.size = Vec2::splat(38.);
            *transform = UiGlobalTransform::from_translation(slot_at(index));
        }
    }
    app
}

/// Where the test layout draws the furnace's slot `index`.
fn slot_at(index: usize) -> Vec2 {
    Vec2::new(500. + index as f32 * 40., 20.)
}

/// The furnace the scene opened.
fn opened(app: &mut App) -> BlockEntityId {
    app.world_mut()
        .run_system_once(|mut w: VoxelWorld<'_, '_>| w.open_furnace(CELL))
        .expect("furnace lookup runs")
        .expect("the scene placed a furnace")
}

/// `count` of the fixture item `name`.
fn stack(app: &App, name: &str, count: u8) -> ItemStack {
    ItemStack::new(common::item(app, name), count)
}

/// Like vanilla furnace menu, a shift-click sends what smelts to the ingredient, other fuel
/// to the fuel slot and anything else across the bag; fuel that does not fit stays put.
/// The result comes out to the hotbar's right end.
#[test]
fn shift_clicks_sort_stacks_by_kind() {
    let mut app = furnace(&[]);
    let bag = [
        (0, stack(&app, "raw_iron", 5)),
        (1, stack(&app, "coal", 3)),
        (2, stack(&app, "planks", 4)),
        (3, stack(&app, "stick", 2)),
    ];
    app.world_mut().resource_mut::<Inventory>().slots =
        bag.into_iter().collect();
    let id = opened(&mut app);
    let ingots = stack(&app, "iron_ingot", 7);
    app.world_mut()
        .resource_mut::<Furnaces>()
        .get_mut(id)
        .expect("opened furnace")
        .slots = [(Furnace::RESULT, ingots)].into_iter().collect();
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    for index in 0..4 {
        click_at(&mut app, center(index), MouseButton::Left);
    }
    click_at(&mut app, slot_at(Furnace::RESULT), MouseButton::Left);
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Released);
    app.update();
    let slots = &app.world().resource::<Furnaces>().get(id).unwrap().slots;
    assert_eq!(
        slots.stack(Furnace::INGREDIENT),
        Some(stack(&app, "raw_iron", 5))
    );
    assert_eq!(slots.stack(Furnace::FUEL), Some(stack(&app, "coal", 3)));
    assert_eq!(slots.stack(Furnace::RESULT), None);
    let bag = app.world().resource::<Inventory>();
    assert_eq!(bag.stack(2), Some(stack(&app, "planks", 4)), "fuel is full");
    assert_eq!(bag.stack(3), None);
    assert_eq!(
        bag.stack(Inventory::HOTBAR),
        Some(stack(&app, "stick", 2)),
        "the hotbar's stick went to main storage"
    );
    assert_eq!(
        bag.stack(Inventory::HOTBAR - 1),
        Some(stack(&app, "iron_ingot", 7))
    );
}

/// The flame shows the fuel left like vanilla screen, a pixel at least while lit, and the
/// arrow the cooking progress; an unlit furnace shows no flame.
#[test]
fn the_flame_and_arrow_follow_the_furnace() {
    let mut app = furnace(&[]);
    let id = opened(&mut app);
    let gauges = |app: &mut App| {
        let world = app.world_mut();
        let mut flame = None;
        let mut arrow = None;
        for (name, node) in world.query::<(&Name, &Node)>().iter(world) {
            match (name.as_str(), node.height, node.width) {
                ("Furnace flame", Val::Percent(fill), _) => flame = Some(fill),
                ("Furnace progress", _, Val::Percent(fill)) => {
                    arrow = Some(fill)
                }
                _ => {}
            }
        }
        // Whole pixels of the flame's 14 and the arrow's 24.
        (
            (flame.expect("flame") * 0.14).round(),
            (arrow.expect("arrow") * 0.24).round(),
        )
    };
    app.world_mut()
        .resource_mut::<Furnaces>()
        .get_mut(id)
        .expect("opened furnace")
        .timers = FurnaceTimers::builder()
        .lit_time_remaining(800)
        .lit_total_time(1600)
        .cooking_time_spent(100)
        .cooking_total_time(200)
        .build();
    app.update();
    assert_eq!(gauges(&mut app), (8., 12.));
    app.world_mut()
        .resource_mut::<Furnaces>()
        .get_mut(id)
        .expect("opened furnace")
        .timers = FurnaceTimers::default();
    app.update();
    assert_eq!(gauges(&mut app), (0., 0.));
}
