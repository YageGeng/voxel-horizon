//! Crafting through ordinary window input: the inventory's 2×2 grid and a crafting table's
//! 3×3 one opened by right-clicking it.
use super::*;
use voxel_inventory::{Container, ItemStack};
use voxel_player::GameSettings;
use voxel_world::VoxelWorld;

const CELL: IVec3 = IVec3::new(2, 1, 1);
/// Where the test layout draws the crafting result.
pub(super) const RESULT: Vec2 = Vec2::new(660., 60.);

/// A focused window over a world with the player facing [`CELL`] and holding `bag`.
fn scene(bag: &[(usize, ItemStack)]) -> App {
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
    app.update();
    app
}

/// The inventory screen over a bag holding `bag`.
fn inventory(bag: &[(usize, ItemStack)]) -> App {
    let mut app = scene(bag);
    for state in [ButtonState::Pressed, ButtonState::Released] {
        key(&mut app, KeyCode::KeyE, state);
        app.update();
    }
    crafting_layout(&mut app, 2);
    app
}

/// A crafting table at [`CELL`], opened by a right click, over a bag holding `bag`.
fn table(bag: &[(usize, ItemStack)]) -> App {
    let mut app = scene(bag);
    let workbench = common::id(&app, "workbench");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(CELL, workbench)
        })
        .expect("world editing system runs")
        .expect("the table fits the loaded air cell");
    app.update();
    for state in [ButtonState::Pressed, ButtonState::Released] {
        button(&mut app, MouseButton::Right, state);
        app.update();
    }
    crafting_layout(&mut app, 3);
    app
}

/// `count` of the fixture item `name`.
fn stack(app: &App, name: &str, count: u8) -> ItemStack {
    ItemStack::new(common::item(app, name), count)
}

/// Lays the bag out like [`layout`] and, to its right, the crafting grid in rows of `width`
/// with its result. Returns how many grid cells the panel shows.
pub(super) fn crafting_layout(app: &mut App, width: usize) -> usize {
    layout(app);
    let world = app.world_mut();
    let mut cells = 0;
    for (name, mut node, mut transform) in world
        .query_filtered::<(&Name, &mut ComputedNode, &mut UiGlobalTransform), With<InventorySlot>>()
        .iter_mut(world)
    {
        let point = if name.as_str() == "Crafting result slot 1" {
            RESULT
        } else if let Some(number) =
            name.as_str().strip_prefix("Crafting grid slot ")
        {
            cells += 1;
            grid(number.parse::<usize>().expect("slot number") - 1, width)
        } else {
            continue;
        };
        node.size = Vec2::splat(38.);
        *transform = UiGlobalTransform::from_translation(point);
    }
    cells
}

/// Where the test layout draws grid cell `index` of a grid `width` cells wide.
pub(super) fn grid(index: usize, width: usize) -> Vec2 {
    Vec2::new(
        500. + (index % width) as f32 * 40.,
        20. + (index / width) as f32 * 40.,
    )
}

/// The count label of the result cell, as the panel draws it.
fn result_label(app: &mut App) -> String {
    let world = app.world_mut();
    let children = world
        .query::<(&Name, &Children)>()
        .iter(world)
        .find(|(name, _)| name.as_str() == "Crafting result slot 1")
        .map(|(_, children)| children.to_vec())
        .expect("result cell");
    children
        .iter()
        .find_map(|&child| world.get::<Text>(child))
        .expect("count label")
        .0
        .clone()
}

/// The player's bag, crafting grid and carried stack.
fn bag(app: &App) -> &Inventory {
    app.world().resource::<Inventory>()
}

/// The name over either crafting result follows the displayed stack and language while
/// the pointer stays still, including when editing the grid clears the result.
#[test]
fn hovering_a_crafting_result_tracks_the_displayed_stack() {
    for (mut app, width) in [(inventory(&[]), 2), (table(&[]), 3)] {
        let planks = stack(&app, "planks", 1);
        app.world_mut().resource_mut::<GameSettings>().language =
            "en_us".into();
        app.world_mut().resource_mut::<Inventory>().crafting =
            [(0, planks), (width, planks)].into_iter().collect();
        pointer(&mut app, RESULT);
        let tooltip = named(&mut app, "Item name").expect("panel tooltip");
        let assert_tooltip = |app: &App, expected: Option<&str>| {
            let world = app.world();
            let shown = (*world.get::<Visibility>(tooltip).unwrap()
                != Visibility::Hidden)
                .then(|| world.get::<Text>(tooltip).unwrap().0.as_str());
            assert_eq!(shown, expected);
        };
        for _ in 0..3 {
            app.update();
            assert_tooltip(&app, Some("Stick"));
        }
        app.world_mut().resource_mut::<GameSettings>().language =
            "zh_cn".into();
        app.update();
        assert_tooltip(&app, Some("木棍"));
        app.world_mut().resource_mut::<Inventory>().crafting =
            Container::default();
        app.update();
        assert_tooltip(&app, None);
    }
}

/// A log placed in the inventory's 2×2 grid shows four planks in the result, which a click
/// takes whole while using up the log; nothing can be put into the result.
#[test]
fn the_inventory_grid_crafts_planks_from_a_log() {
    let mut app = inventory(&[]);
    let log = |app: &App, count| stack(app, "log", count);
    app.world_mut().resource_mut::<Inventory>().slots =
        [(9, log(&app, 3))].into_iter().collect();
    assert_eq!(crafting_layout(&mut app, 2), 4);
    click_slot(&mut app, 9, MouseButton::Left);
    click_at(&mut app, grid(3, 2), MouseButton::Right);
    click_slot(&mut app, 9, MouseButton::Left);
    assert_eq!(result_label(&mut app), "4");
    click_at(&mut app, RESULT, MouseButton::Right);
    let planks = stack(&app, "planks", 4);
    assert_eq!(bag(&app).carried, Some(planks));
    assert_eq!(bag(&app).crafting.stack(3), None);
    assert_eq!(result_label(&mut app), "");
    click_at(&mut app, RESULT, MouseButton::Left);
    assert_eq!(bag(&app).carried, Some(planks), "the result takes nothing");
    assert_eq!(bag(&app).stack(9), Some(log(&app, 2)));
}

/// A shift-click on the result crafts again and again into the hotbar from its right end
/// until the logs run out.
#[test]
fn shift_clicking_the_result_crafts_every_log() {
    let mut app = inventory(&[]);
    let logs = stack(&app, "log", 3);
    app.world_mut().resource_mut::<Inventory>().crafting =
        [(0, logs)].into_iter().collect();
    app.update();
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click_at(&mut app, RESULT, MouseButton::Left);
    assert_eq!(bag(&app).stack(8), Some(stack(&app, "planks", 12)));
    assert_eq!(bag(&app).crafting, Container::default());
}

/// A right-clicked crafting table shows a 3×3 grid whose pickaxe pattern a shift-click on the
/// result crafts twice, one pickaxe per hotbar slot, using up both rows of ingredients.
#[test]
fn a_crafting_table_crafts_pickaxes() {
    let mut app = table(&[]);
    assert_eq!(crafting_layout(&mut app, 3), 9);
    let planks = stack(&app, "planks", 2);
    let sticks = stack(&app, "stick", 2);
    app.world_mut().resource_mut::<Inventory>().crafting = [
        (0, planks),
        (1, planks),
        (2, planks),
        (4, sticks),
        (7, sticks),
    ]
    .into_iter()
    .collect();
    app.update();
    key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
    click_at(&mut app, RESULT, MouseButton::Left);
    let pickaxe = Some(stack(&app, "stone_pickaxe", 1));
    assert_eq!((bag(&app).stack(8), bag(&app).stack(7)), (pickaxe, pickaxe));
    assert_eq!(bag(&app).crafting, Container::default());
}

/// Closing the menu puts the grid's stacks back into the bag, like the carried one.
#[test]
fn closing_returns_the_grid_to_the_bag() {
    let mut app = inventory(&[]);
    let logs = stack(&app, "log", 5);
    app.world_mut().resource_mut::<Inventory>().crafting =
        [(1, logs)].into_iter().collect();
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    app.update();
    assert_eq!(bag(&app).crafting, Container::default());
    assert_eq!(bag(&app).stack(0), Some(logs));
}

/// Closing the menu returns a grid of four full stacks, more items than a byte counts.
#[test]
fn closing_returns_a_full_grid() {
    let mut app = inventory(&[]);
    let logs = stack(&app, "log", 64);
    app.world_mut().resource_mut::<Inventory>().crafting =
        (0..4).map(|cell| (cell, logs)).collect();
    key(&mut app, KeyCode::KeyE, ButtonState::Pressed);
    app.update();
    assert_eq!(bag(&app).crafting, Container::default());
    assert!((0..4).all(|slot| bag(&app).stack(slot) == Some(logs)));
}

/// Replacing the table under an open menu, even with a block still in reach, closes it, and
/// the grid returns to the bag.
#[test]
fn replacing_the_table_closes_its_menu() {
    let mut app = table(&[]);
    let sticks = stack(&app, "stick", 2);
    app.world_mut().resource_mut::<Inventory>().crafting =
        [(4, sticks)].into_iter().collect();
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(CELL, stone)
        })
        .expect("world editing system runs")
        .expect("the table cell is loaded");
    app.update();
    app.update();
    assert_eq!(crafting_layout(&mut app, 3), 0);
    assert_eq!(bag(&app).stack(0), Some(sticks));
}
