//! Vanilla furnace ticks: lighting from fuel, cooking while lit, and how the progress falls
//! back or restarts.
use voxel_inventory::{
    Furnace, FurnaceTimers, Ingredient, Item, ItemStack, RecipeBook, Smelting,
    TransferAmount,
};

const RAW_IRON: Item = Item::new(1, 64);
const IRON: Item = Item::new(2, 64);
const COAL: Item = Item::new(3, 64);
const STONE: Item = Item::new(4, 64);
const SAND: Item = Item::new(5, 64);
const GLASS: Item = Item::new(6, 64);

/// Raw iron and sand cook in 200 ticks; coal burns 1600.
fn book() -> RecipeBook {
    RecipeBook::default()
        .with_smelting([
            Smelting::new(Ingredient::from(RAW_IRON), IRON, 200)
                .expect("iron recipe"),
            Smelting::new(Ingredient::from(SAND), GLASS, 200)
                .expect("glass recipe"),
        ])
        .with_fuels([(COAL.id(), 1600)])
}

/// An empty furnace into which `ingredient`, `fuel` and `result` were just put.
fn furnace(
    ingredient: Option<ItemStack>,
    fuel: Option<ItemStack>,
    result: Option<ItemStack>,
) -> Furnace {
    let mut furnace = Furnace::default();
    furnace.slots = [ingredient, fuel, result]
        .into_iter()
        .enumerate()
        .filter_map(|(slot, stack)| Some((slot, stack?)))
        .collect();
    furnace
}

/// Runs `ticks` game ticks.
fn run(furnace: &mut Furnace, book: &RecipeBook, ticks: u32) {
    for _ in 0..ticks {
        furnace.tick(book);
    }
}

/// One coal lights the furnace for 1600 ticks and cooks exactly eight items, 200 ticks each,
/// taking the second coal only when the first is spent.
#[test]
fn one_coal_cooks_eight_items() {
    let book = book();
    let mut oven = furnace(
        Some(ItemStack::new(RAW_IRON, 10)),
        Some(ItemStack::new(COAL, 2)),
        None,
    );
    oven.tick(&book);
    assert!(oven.is_lit());
    assert_eq!(
        oven.slots.stack(Furnace::FUEL),
        Some(ItemStack::new(COAL, 1))
    );
    assert_eq!(oven.timers.lit_total_time, 1600);
    run(&mut oven, &book, 199);
    assert_eq!(
        oven.slots.stack(Furnace::RESULT),
        Some(ItemStack::new(IRON, 1))
    );
    run(&mut oven, &book, 1400);
    assert_eq!(
        oven.slots.stack(Furnace::RESULT),
        Some(ItemStack::new(IRON, 8))
    );
    assert_eq!(
        oven.slots.stack(Furnace::FUEL),
        Some(ItemStack::new(COAL, 1))
    );
    assert_eq!(oven.timers.lit_time_remaining, 1);
    // The spent coal is replaced in the same tick, so the furnace never goes out.
    oven.tick(&book);
    assert!(oven.is_lit());
    assert_eq!(oven.timers.lit_time_remaining, 1600);
    assert_eq!(oven.slots.stack(Furnace::FUEL), None);
}

/// A full result slot, or one holding something else, keeps the furnace out and the
/// progress at zero; so does fuel that does not burn.
#[test]
fn a_blocked_result_or_no_fuel_does_not_light() {
    let book = book();
    for mut oven in [
        furnace(
            Some(ItemStack::new(RAW_IRON, 1)),
            Some(ItemStack::new(COAL, 1)),
            Some(ItemStack::new(IRON, 64)),
        ),
        furnace(
            Some(ItemStack::new(RAW_IRON, 1)),
            Some(ItemStack::new(COAL, 1)),
            Some(ItemStack::new(GLASS, 1)),
        ),
        furnace(
            Some(ItemStack::new(RAW_IRON, 1)),
            Some(ItemStack::new(STONE, 1)),
            None,
        ),
        furnace(
            Some(ItemStack::new(STONE, 1)),
            Some(ItemStack::new(COAL, 1)),
            None,
        ),
    ] {
        let fuel = oven.slots.stack(Furnace::FUEL);
        run(&mut oven, &book, 10);
        assert!(!oven.is_lit());
        assert_eq!(oven.slots.stack(Furnace::FUEL), fuel);
        assert_eq!(oven.timers.cooking_time_spent, 0);
    }
}

/// Taking the ingredient out while lit zeroes the progress; once the fuel runs out the
/// progress falls back two ticks at a time.
#[test]
fn progress_resets_without_ingredient_and_decays_when_out() {
    let book = book();
    let mut oven = furnace(
        Some(ItemStack::new(RAW_IRON, 1)),
        Some(ItemStack::new(COAL, 1)),
        None,
    );
    run(&mut oven, &book, 50);
    assert_eq!(oven.timers.cooking_time_spent, 50);
    assert!((oven.cooking_progress() - 0.25).abs() < 1e-6);
    oven.slots.take(Furnace::INGREDIENT, TransferAmount::Stack);
    oven.tick(&book);
    assert_eq!(oven.timers.cooking_time_spent, 0);

    let mut cooling = furnace(Some(ItemStack::new(RAW_IRON, 1)), None, None);
    // A first tick sees the ingredient arrive.
    cooling.tick(&book);
    cooling.timers = FurnaceTimers::builder()
        .lit_time_remaining(1)
        .lit_total_time(1600)
        .cooking_time_spent(50)
        .cooking_total_time(200)
        .build();
    cooling.tick(&book);
    assert!(!cooling.is_lit());
    assert_eq!(cooling.timers.cooking_time_spent, 48);
    run(&mut cooling, &book, 24);
    assert_eq!(cooling.timers.cooking_time_spent, 0);
}

/// A furnace saved before its first tick counted the ingredient's cooking time comes back
/// with a total of zero, and still turns out its item instead of cooking forever.
#[test]
fn a_furnace_saved_before_its_first_tick_still_cooks() {
    let book = book();
    let mut oven = Furnace::new(
        [
            (Furnace::INGREDIENT, ItemStack::new(RAW_IRON, 2)),
            (Furnace::FUEL, ItemStack::new(COAL, 1)),
        ]
        .into_iter()
        .collect(),
        FurnaceTimers::default(),
    );
    run(&mut oven, &book, 201);
    assert_eq!(
        oven.slots.stack(Furnace::RESULT),
        Some(ItemStack::new(IRON, 2))
    );
}

/// Swapping the ingredient for another restarts the progress with the new recipe's time;
/// more of the same keeps it.
#[test]
fn a_different_ingredient_restarts_the_progress() {
    let book = book();
    let mut oven = furnace(
        Some(ItemStack::new(RAW_IRON, 1)),
        Some(ItemStack::new(COAL, 1)),
        None,
    );
    run(&mut oven, &book, 30);
    oven.slots = [(Furnace::INGREDIENT, ItemStack::new(RAW_IRON, 5))]
        .into_iter()
        .collect();
    oven.tick(&book);
    assert_eq!(oven.timers.cooking_time_spent, 31, "more of the same");
    oven.slots = [(Furnace::INGREDIENT, ItemStack::new(SAND, 5))]
        .into_iter()
        .collect();
    oven.tick(&book);
    assert_eq!(
        oven.timers.cooking_time_spent, 1,
        "restarted, then cooked a tick"
    );
    assert_eq!(oven.timers.cooking_total_time, 200);
    assert!((oven.lit_progress() - 1569. / 1600.).abs() < 1e-6);
}
