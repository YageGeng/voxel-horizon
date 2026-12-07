//! A furnace's screen, like vanilla `FurnaceMenu`: the fuel slot takes only fuel, the result
//! slot only gives, shift-clicks go by the item's kind, and Mouse Tweaks treats the result
//! like a crafting result.
use voxel_inventory::{
    Button, Container, ContainerMenu, Ingredient, Item, ItemFilter, ItemStack,
    MenuSlot, QuickMove, RecipeBook, Route, Section, SectionKind, Smelting,
    Spread,
};

/// Containers in the order every menu borrows them, as in the game.
const BAG: usize = 0;
const FURNACE_BOX: usize = 2;

/// Sections of the furnace screen.
const INGREDIENT: usize = 0;
const FUEL: usize = 1;
const RESULT: usize = 2;
const MAIN: usize = 3;
const HOTBAR: usize = 4;

/// The furnace screen: the ingredient, fuel and result, then main storage and the hotbar.
const FURNACE: &[Section] = &[
    Section {
        container: FURNACE_BOX,
        cells: 0..1,
        moves: &[QuickMove::any(&[&[
            Route::from_start(MAIN),
            Route::from_start(HOTBAR),
        ]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: FURNACE_BOX,
        cells: 1..2,
        moves: &[QuickMove::any(&[&[
            Route::from_start(MAIN),
            Route::from_start(HOTBAR),
        ]])],
        kind: SectionKind::Slots(ItemFilter::Fuel),
    },
    Section {
        container: FURNACE_BOX,
        cells: 2..3,
        moves: &[QuickMove::any(&[&[
            Route::from_end(HOTBAR),
            Route::from_end(MAIN),
        ]])],
        kind: SectionKind::Slots(ItemFilter::Nothing),
    },
    Section {
        container: BAG,
        cells: 9..36,
        moves: &[
            QuickMove {
                when: ItemFilter::Smeltable,
                routes: &[&[Route::from_start(INGREDIENT)]],
            },
            QuickMove {
                when: ItemFilter::Fuel,
                routes: &[&[Route::from_start(FUEL)]],
            },
            QuickMove::any(&[&[Route::from_start(HOTBAR)]]),
        ],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 0..9,
        moves: &[
            QuickMove {
                when: ItemFilter::Smeltable,
                routes: &[&[Route::from_start(INGREDIENT)]],
            },
            QuickMove {
                when: ItemFilter::Fuel,
                routes: &[&[Route::from_start(FUEL)]],
            },
            QuickMove::any(&[&[Route::from_start(MAIN)]]),
        ],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
];

const STONE: Item = Item::new(1, 64);
const RAW_IRON: Item = Item::new(2, 64);
const IRON: Item = Item::new(3, 64);
const COAL: Item = Item::new(4, 64);
const LOG: Item = Item::new(5, 64);
const CHARCOAL: Item = Item::new(6, 64);

/// `count` of `item`.
fn stack(item: Item, count: u8) -> ItemStack {
    ItemStack::new(item, count)
}

/// Slot `index` of `section`.
fn at(section: usize, index: usize) -> MenuSlot {
    MenuSlot { section, index }
}

/// Raw iron and logs smelt; coal and logs burn.
fn book() -> RecipeBook {
    RecipeBook::default()
        .with_smelting([
            Smelting::new(Ingredient::from(RAW_IRON), IRON, 200)
                .expect("iron recipe"),
            Smelting::new(Ingredient::from(LOG), CHARCOAL, 200)
                .expect("charcoal recipe"),
        ])
        .with_fuels([(COAL.id(), 1600), (LOG.id(), 300)])
}

/// A player's bag, the unused crafting grid, a furnace and the carried stack.
#[derive(Default)]
struct Scene {
    bag: Container<36>,
    grid: Container<9>,
    furnace: Container<3>,
    carried: Option<ItemStack>,
}

impl Scene {
    /// The furnace screen over these containers with `book`.
    fn menu<'a>(&'a mut self, book: &'a RecipeBook) -> ContainerMenu<'a> {
        ContainerMenu::new(FURNACE, &mut self.carried)
            .with(&mut self.bag)
            .with(&mut self.grid)
            .with(&mut self.furnace)
            .recipes(book)
    }
}

/// The fuel slot takes only fuel, by click, right drag, drag split and number key; a stack
/// that is no fuel is neither put down nor swapped in.
#[test]
fn the_fuel_slot_takes_only_fuel() {
    let book = book();
    let fuel = at(FUEL, 0);
    let mut scene = Scene {
        carried: Some(stack(STONE, 4)),
        ..Scene::default()
    };
    let mut menu = scene.menu(&book);
    menu.click(fuel, Button::Left);
    menu.drip(fuel);
    assert!(!Spread::default().paint(&menu, fuel));
    assert_eq!(menu.stack(fuel), None);
    assert_eq!(menu.carried(), Some(stack(STONE, 4)));
    drop(menu);

    scene.furnace = [(1, stack(COAL, 2))].into_iter().collect();
    let mut menu = scene.menu(&book);
    menu.click(fuel, Button::Left);
    assert_eq!(menu.stack(fuel), Some(stack(COAL, 2)), "no swap");
    assert_eq!(menu.carried(), Some(stack(STONE, 4)));
    drop(menu);

    scene.carried = Some(stack(COAL, 5));
    let mut menu = scene.menu(&book);
    menu.drip(fuel);
    menu.click(fuel, Button::Left);
    assert_eq!(menu.stack(fuel), Some(stack(COAL, 7)));
    assert_eq!(menu.carried(), None);
    drop(menu);

    // Number keys: stone cannot swap in, coal can swap out into an empty hotbar slot.
    scene.bag = [(0, stack(STONE, 1))].into_iter().collect();
    let mut menu = scene.menu(&book);
    menu.swap(fuel, at(HOTBAR, 0));
    assert_eq!(menu.stack(fuel), Some(stack(COAL, 7)));
    menu.swap(fuel, at(HOTBAR, 1));
    assert_eq!(menu.stack(at(HOTBAR, 1)), Some(stack(COAL, 7)));
    menu.swap(fuel, at(HOTBAR, 0));
    assert_eq!(menu.stack(fuel), None, "stone is no fuel");
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(stack(STONE, 1)));
}

/// The result slot only gives: an empty pointer takes all or half, a carried stack of the
/// same kind takes it only whole, and nothing is ever put into it.
#[test]
fn the_result_slot_only_gives() {
    let book = book();
    let result = at(RESULT, 0);
    let mut scene = Scene {
        furnace: [(2, stack(IRON, 10))].into_iter().collect(),
        ..Scene::default()
    };
    let mut menu = scene.menu(&book);
    menu.click(result, Button::Right);
    assert_eq!(menu.carried(), Some(stack(IRON, 5)));
    menu.click(result, Button::Left);
    assert_eq!(menu.carried(), Some(stack(IRON, 10)), "the rest, whole");
    menu.click(result, Button::Left);
    assert_eq!(menu.stack(result), None, "nothing goes back in");
    assert!(!Spread::default().paint(&menu, result));
    menu.drip(result);
    assert_eq!(menu.stack(result), None);
    drop(menu);

    for held in [stack(IRON, 60), stack(STONE, 1)] {
        scene.furnace = [(2, stack(IRON, 5))].into_iter().collect();
        scene.carried = Some(held);
        scene.menu(&book).click(result, Button::Left);
        assert_eq!(scene.carried, Some(held), "not all of it fits");
        assert_eq!(scene.furnace.stack(2), Some(stack(IRON, 5)));
    }

    // Number keys move the result into an empty hotbar slot, never anything into it.
    scene.carried = None;
    scene.bag = [(0, stack(IRON, 1))].into_iter().collect();
    let mut menu = scene.menu(&book);
    menu.swap(result, at(HOTBAR, 0));
    assert_eq!(menu.stack(result), Some(stack(IRON, 5)));
    menu.swap(result, at(HOTBAR, 1));
    assert_eq!(menu.stack(at(HOTBAR, 1)), Some(stack(IRON, 5)));
    menu.swap(result, at(HOTBAR, 0));
    assert_eq!(menu.stack(result), None);
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(stack(IRON, 1)));
}

/// A double-click collects from the result only what fits whole.
#[test]
fn double_click_takes_the_result_only_whole() {
    let book = book();
    let mut scene = Scene {
        bag: [(9, stack(IRON, 2))].into_iter().collect(),
        furnace: [(2, stack(IRON, 10))].into_iter().collect(),
        carried: Some(stack(IRON, 56)),
        ..Scene::default()
    };
    scene.menu(&book).collect(at(MAIN, 1));
    assert_eq!(scene.carried, Some(stack(IRON, 58)));
    assert_eq!(scene.furnace.stack(2), Some(stack(IRON, 10)));
    scene.carried = Some(stack(IRON, 50));
    scene.menu(&book).collect(at(MAIN, 1));
    assert_eq!(scene.carried, Some(stack(IRON, 60)));
    assert_eq!(scene.furnace.stack(2), None);
}

/// Mouse Tweaks' wheel moves the result only whole, either way, and pushes into the first
/// empty slot that takes the item: coal into an empty furnace lands in the ingredient slot.
#[test]
fn the_wheel_moves_the_result_whole() {
    let book = book();
    let result = at(RESULT, 0);
    let mut scene = Scene {
        bag: (1..36)
            .map(|slot| (slot, stack(STONE, 64)))
            .chain([(0, stack(IRON, 60))])
            .collect(),
        furnace: [(2, stack(IRON, 10))].into_iter().collect(),
        ..Scene::default()
    };
    let mut menu = scene.menu(&book);
    menu.push(result);
    menu.pull(at(HOTBAR, 0));
    assert_eq!(menu.stack(result), Some(stack(IRON, 10)), "no room for all");
    drop(menu);
    scene.bag = [(0, stack(IRON, 50))].into_iter().collect();
    scene.menu(&book).pull(at(HOTBAR, 0));
    assert_eq!(scene.bag.stack(0), Some(stack(IRON, 60)));
    scene.bag = Container::default();
    scene.furnace = [(2, stack(IRON, 10))].into_iter().collect();
    scene.menu(&book).push(result);
    assert_eq!(
        scene.bag.stack(9),
        Some(stack(IRON, 10)),
        "main storage first"
    );

    scene.bag = [(9, stack(COAL, 3))].into_iter().collect();
    scene.furnace = Container::default();
    scene.menu(&book).push(at(MAIN, 0));
    assert_eq!(scene.furnace.stack(0), Some(stack(COAL, 1)));
}

/// Shift-clicks go by kind like vanilla furnace: what smelts only into the ingredient slot,
/// other fuel only into the fuel slot, anything else between main storage and the hotbar.
/// The furnace's slots go to main storage first, the result to the hotbar's right end.
#[test]
fn shift_clicks_go_by_the_items_kind() {
    let book = book();
    let mut scene = Scene {
        bag: [
            (9, stack(LOG, 8)),
            (10, stack(COAL, 4)),
            (11, stack(STONE, 2)),
            (12, stack(RAW_IRON, 3)),
        ]
        .into_iter()
        .collect(),
        ..Scene::default()
    };
    let mut menu = scene.menu(&book);
    menu.quick_move(at(MAIN, 0));
    menu.quick_move(at(MAIN, 1));
    menu.quick_move(at(MAIN, 2));
    assert_eq!(menu.stack(at(INGREDIENT, 0)), Some(stack(LOG, 8)));
    assert_eq!(menu.stack(at(FUEL, 0)), Some(stack(COAL, 4)));
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(stack(STONE, 2)));
    menu.quick_move(at(MAIN, 3));
    assert_eq!(
        menu.stack(at(MAIN, 3)),
        Some(stack(RAW_IRON, 3)),
        "the ingredient slot is taken, and raw iron goes nowhere else"
    );
    menu.quick_move(at(HOTBAR, 0));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stack(STONE, 2)));
    menu.quick_move(at(INGREDIENT, 0));
    assert_eq!(menu.stack(at(MAIN, 1)), Some(stack(LOG, 8)));
    drop(menu);

    scene.furnace = [(2, stack(IRON, 70 - 64))].into_iter().collect();
    scene.menu(&book).quick_move(at(RESULT, 0));
    assert_eq!(scene.bag.stack(8), Some(stack(IRON, 6)));
}
