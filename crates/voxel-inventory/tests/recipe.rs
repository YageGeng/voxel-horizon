//! Vanilla crafting recipes: shaped patterns anywhere in the grid and mirrored, shapeless lists
//! in any order, and the load-time checks with vanilla wording.
use voxel_inventory::{
    Ingredient, Item, ItemStack, Recipe, RecipeBook, RecipeError,
};

const LOG: Item = Item::new(1, 64);
const BIRCH: Item = Item::new(2, 64);
const PLANKS: Item = Item::new(3, 64);
const STICK: Item = Item::new(4, 64);
const PICKAXE: Item = Item::new(5, 1);

/// One `item` in a grid cell.
fn one(item: Item) -> Option<ItemStack> {
    Some(ItemStack::new(item, 1))
}

/// Vanilla wooden pickaxe: a row of planks over two sticks.
fn pickaxe() -> Recipe {
    Recipe::shaped(
        &["###", " | ", " | "],
        [
            ("#", Ingredient::from(PLANKS)),
            ("|", Ingredient::from(STICK)),
        ],
        ItemStack::new(PICKAXE, 1),
    )
    .expect("vanilla pickaxe pattern")
}

/// Vanilla sticks: two planks stacked, a 1×2 pattern.
fn sticks() -> Recipe {
    Recipe::shaped(
        &["#", "#"],
        [("#", Ingredient::from(PLANKS))],
        ItemStack::new(STICK, 4),
    )
    .expect("vanilla stick pattern")
}

/// A shaped pattern matches wherever it lies in the grid, as drawn or mirrored, and fails with
/// any extra item or in a grid too small for it.
#[test]
fn shaped_patterns_match_anywhere_and_mirrored() {
    let book: RecipeBook = [sticks(), pickaxe()].into_iter().collect();
    let mut grid = [None; 9];
    grid[2] = one(PLANKS);
    grid[5] = one(PLANKS);
    assert_eq!(book.craft(&grid, 3), Some(ItemStack::new(STICK, 4)));
    grid[3] = one(LOG);
    assert_eq!(book.craft(&grid, 3), None, "an extra item spoils it");

    let small = [one(PLANKS), None, one(PLANKS), None];
    assert_eq!(book.craft(&small, 2), Some(ItemStack::new(STICK, 4)));

    let pick = [
        one(PLANKS),
        one(PLANKS),
        one(PLANKS),
        None,
        one(STICK),
        None,
        None,
        one(STICK),
        None,
    ];
    assert_eq!(book.craft(&pick, 3), Some(ItemStack::new(PICKAXE, 1)));
    let lopsided = Recipe::shaped(
        &["## ", "#| "],
        [
            ("#", Ingredient::from(PLANKS)),
            ("|", Ingredient::from(STICK)),
        ],
        ItemStack::new(PICKAXE, 1),
    )
    .unwrap();
    let book: RecipeBook = [lopsided].into_iter().collect();
    let mirrored = [one(PLANKS), one(PLANKS), one(STICK), one(PLANKS)];
    assert_eq!(book.craft(&mirrored, 2), Some(ItemStack::new(PICKAXE, 1)));
    let upside_down = [one(STICK), one(PLANKS), one(PLANKS), one(PLANKS)];
    assert_eq!(
        book.craft(&upside_down, 2),
        None,
        "only left-right mirroring"
    );
}

/// A 2×2 grid cannot hold a 3-wide pattern, however it is filled.
#[test]
fn a_small_grid_cannot_craft_a_big_pattern() {
    let book: RecipeBook = [pickaxe()].into_iter().collect();
    assert_eq!(book.craft(&[one(PLANKS); 4], 2), None);
}

/// A shapeless list pairs each item with its own ingredient in any order, and a tag or item
/// list accepts any of its items.
#[test]
fn shapeless_lists_match_in_any_order() {
    let logs: Ingredient = [LOG.id(), BIRCH.id()].into_iter().collect();
    let planks =
        Recipe::shapeless(vec![logs.clone()], ItemStack::new(PLANKS, 4))
            .unwrap();
    let pair = Recipe::shapeless(
        vec![Ingredient::from(STICK), logs],
        ItemStack::new(PICKAXE, 1),
    )
    .unwrap();
    let book: RecipeBook = [planks, pair].into_iter().collect();
    assert_eq!(
        book.craft(&[None, None, None, one(BIRCH)], 2),
        Some(ItemStack::new(PLANKS, 4))
    );
    assert_eq!(
        book.craft(&[one(BIRCH), None, None, one(STICK)], 2),
        Some(ItemStack::new(PICKAXE, 1))
    );
    assert_eq!(book.craft(&[one(BIRCH), one(LOG), None, None], 2), None);
    assert_eq!(book.craft(&[None; 4], 2), None);
}

/// A full shapeless grid backtracks when an early item takes an ingredient a later one needs,
/// and refuses, without trying every ordering, a grid one ingredient can never take.
#[test]
fn shapeless_grids_backtrack_and_refuse() {
    let either: Ingredient = [LOG.id(), STICK.id()].into_iter().collect();
    let ingredients = std::iter::once(either)
        .chain(std::iter::repeat_n(Ingredient::from(LOG), 7))
        .chain([Ingredient::from(STICK)])
        .collect();
    let book: RecipeBook =
        [Recipe::shapeless(ingredients, ItemStack::new(PICKAXE, 1)).unwrap()]
            .into_iter()
            .collect();
    let mut grid = [one(LOG); 9];
    assert_eq!(
        book.craft(&grid, 3),
        None,
        "nothing takes the stick ingredient"
    );
    grid[0] = one(STICK);
    assert_eq!(book.craft(&grid, 3), Some(ItemStack::new(PICKAXE, 1)));
}

/// The first matching recipe wins.
#[test]
fn the_first_matching_recipe_wins() {
    let first =
        Recipe::shapeless(vec![LOG.into()], ItemStack::new(PLANKS, 4)).unwrap();
    let second =
        Recipe::shapeless(vec![LOG.into()], ItemStack::new(STICK, 1)).unwrap();
    let book: RecipeBook = [first, second].into_iter().collect();
    assert_eq!(book.craft(&[one(LOG)], 1), Some(ItemStack::new(PLANKS, 4)));
}

/// Malformed recipes are refused with vanilla messages.
#[test]
fn malformed_recipes_are_refused() {
    let planks = || [("#", Ingredient::from(PLANKS))];
    let result = ItemStack::new(STICK, 1);
    let shaped = |pattern: &[&str]| {
        Recipe::shaped(pattern, planks(), result).unwrap_err()
    };
    assert_eq!(shaped(&[]), RecipeError::EmptyPattern);
    assert_eq!(shaped(&["   "]), RecipeError::EmptyPattern);
    assert_eq!(shaped(&["#", "#", "#", "#"]), RecipeError::TooManyRows);
    assert_eq!(shaped(&["####"]), RecipeError::TooManyColumns);
    assert_eq!(shaped(&["##", "#"]), RecipeError::RaggedPattern);
    assert_eq!(shaped(&["#x"]), RecipeError::UndefinedSymbol('x'));
    assert_eq!(
        Recipe::shaped(
            &["#"],
            [("#", PLANKS.into()), ("|", STICK.into())],
            result
        )
        .unwrap_err(),
        RecipeError::UnusedSymbols("|".into())
    );
    assert_eq!(
        Recipe::shaped(&["#"], [("##", Ingredient::from(PLANKS))], result)
            .unwrap_err(),
        RecipeError::LongSymbol("##".into())
    );
    assert_eq!(
        Recipe::shaped(&["#"], [(" ", Ingredient::from(PLANKS))], result)
            .unwrap_err(),
        RecipeError::SpaceSymbol
    );
    assert_eq!(
        Recipe::shapeless(vec![], result).unwrap_err(),
        RecipeError::IngredientCount(0)
    );
    assert_eq!(
        Recipe::shapeless(vec![[].into_iter().collect()], result).unwrap_err(),
        RecipeError::EmptyIngredient
    );
    assert_eq!(
        Recipe::shapeless(vec![LOG.into()], ItemStack::new(PICKAXE, 2))
            .unwrap_err(),
        RecipeError::ResultCount { count: 2, max: 1 }
    );
    assert_eq!(
        RecipeError::UndefinedSymbol('x').to_string(),
        "Pattern references symbol 'x' but it's not defined in the key"
    );
}
