//! Vanilla crafting recipes: shaped patterns and shapeless ingredient lists, matched against a
//! crafting grid like `ShapedRecipePattern`, `ShapelessRecipe` and `CraftingInput`; and what
//! a furnace cooks and burns, like `SmeltingRecipe` and `FuelValues`.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Item, ItemStack};

/// The items one recipe slot accepts, like vanilla `Ingredient`. Items compare by id only,
/// so a worn tool still counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ingredient(BTreeSet<u16>);

impl Ingredient {
    /// Whether no item can satisfy this ingredient.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `item` is one of the accepted items.
    #[must_use]
    pub fn contains(&self, item: Item) -> bool {
        self.0.contains(&item.id())
    }

    /// Whether `stack` is one of the accepted items.
    fn test(&self, stack: ItemStack) -> bool {
        self.0.contains(&stack.item.id())
    }
}

impl FromIterator<u16> for Ingredient {
    /// Accepts the items with these ids, as a tag or an item list resolves to.
    fn from_iter<I: IntoIterator<Item = u16>>(ids: I) -> Self {
        Self(ids.into_iter().collect())
    }
}

impl From<Item> for Ingredient {
    /// Accepts exactly `item`.
    fn from(item: Item) -> Self {
        Self(BTreeSet::from([item.id()]))
    }
}

/// Why a recipe is invalid, worded like vanilla recipe codec errors.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RecipeError {
    #[error("Invalid pattern: empty pattern not allowed")]
    EmptyPattern,
    #[error("Invalid pattern: too many rows, 3 is maximum")]
    TooManyRows,
    #[error("Invalid pattern: too many columns, 3 is maximum")]
    TooManyColumns,
    #[error("Invalid pattern: each row must be the same width")]
    RaggedPattern,
    #[error(
        "Invalid key entry: '{0}' is an invalid symbol (must be 1 character only)."
    )]
    LongSymbol(String),
    #[error("Invalid key entry: ' ' is a reserved symbol.")]
    SpaceSymbol,
    #[error("Pattern references symbol '{0}' but it's not defined in the key")]
    UndefinedSymbol(char),
    #[error("Key defines symbols that aren't used in pattern: {0}")]
    UnusedSymbols(String),
    #[error("{0} ingredients, 1 to 9 allowed")]
    IngredientCount(usize),
    #[error("an ingredient accepts no item")]
    EmptyIngredient,
    #[error("result count {count} is outside 1..={max}")]
    ResultCount { count: u8, max: u8 },
    #[error("cookingtime must be positive")]
    CookingTime,
}

/// One crafting recipe and what it makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    shape: Shape,
    result: ItemStack,
}

/// How a recipe's ingredients must lie in the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shape {
    /// Vanilla shaped pattern, trimmed of empty rows and columns: `width` columns of cells,
    /// row by row, `None` for a cell that must stay empty.
    Shaped {
        width: usize,
        cells: Vec<Option<Ingredient>>,
    },
    /// Vanilla shapeless list: each ingredient takes one occupied cell, anywhere.
    Shapeless(Vec<Ingredient>),
}

impl Recipe {
    /// The largest grid side, vanilla `ShapedRecipePattern.MAX_SIZE`.
    const MAX_SIDE: usize = 3;
    /// Each occupied cell takes at most one shapeless ingredient.
    const MAX_INGREDIENTS: usize = Self::MAX_SIDE * Self::MAX_SIDE;

    /// Vanilla `crafting_shaped`: `pattern` rows of symbols, each symbol an ingredient of
    /// `key` and a space an empty cell, trimmed of empty rows and columns like vanilla
    /// `shrink`.
    ///
    /// # Errors
    /// The pattern or key is malformed, a symbol is missing from or unused by the other, an
    /// ingredient accepts nothing, or the result count does not fit one stack.
    pub fn shaped<'k>(
        pattern: &[impl AsRef<str>],
        key: impl IntoIterator<Item = (&'k str, Ingredient)>,
        result: ItemStack,
    ) -> Result<Self, RecipeError> {
        let rows: Vec<Vec<char>> = pattern
            .iter()
            .map(|row| row.as_ref().chars().collect())
            .collect();
        let width = rows.first().ok_or(RecipeError::EmptyPattern)?.len();
        if rows.len() > Self::MAX_SIDE {
            return Err(RecipeError::TooManyRows);
        }
        if rows.iter().any(|row| row.len() > Self::MAX_SIDE) {
            return Err(RecipeError::TooManyColumns);
        }
        if rows.iter().any(|row| row.len() != width) {
            return Err(RecipeError::RaggedPattern);
        }
        let mut symbols = BTreeMap::new();
        for (symbol, ingredient) in key {
            let mut chars = symbol.chars();
            let (Some(char), None) = (chars.next(), chars.next()) else {
                return Err(RecipeError::LongSymbol(symbol.to_owned()));
            };
            if char == ' ' {
                return Err(RecipeError::SpaceSymbol);
            }
            symbols.insert(char, ingredient);
        }
        // Vanilla shrink: the bounding box of every non-space symbol.
        let filled = |c: &char| *c != ' ';
        let used = |row: &Vec<char>| row.iter().any(filled);
        let top = rows
            .iter()
            .position(used)
            .ok_or(RecipeError::EmptyPattern)?;
        let bottom = rows.iter().rposition(used).unwrap_or(top);
        let kept = || rows.iter().skip(top).take(bottom + 1 - top);
        let left = kept()
            .filter_map(|row| row.iter().position(filled))
            .min()
            .unwrap_or(0);
        let right = kept()
            .filter_map(|row| row.iter().rposition(filled))
            .max()
            .unwrap_or(left);
        let width = right + 1 - left;
        let mut unused: BTreeSet<char> = symbols.keys().copied().collect();
        let cells = kept()
            .flat_map(|row| row.iter().skip(left).take(width).copied())
            .map(|symbol| {
                if symbol == ' ' {
                    return Ok(None);
                }
                unused.remove(&symbol);
                symbols
                    .get(&symbol)
                    .cloned()
                    .map(Some)
                    .ok_or(RecipeError::UndefinedSymbol(symbol))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !unused.is_empty() {
            return Err(RecipeError::UnusedSymbols(
                unused.into_iter().collect(),
            ));
        }
        Self::checked(Shape::Shaped { width, cells }, result)
    }

    /// Vanilla `crafting_shapeless`: one to nine ingredients, each taking one occupied cell.
    ///
    /// # Errors
    /// The ingredient count is outside one to nine, an ingredient accepts nothing, or the
    /// result count does not fit one stack.
    pub fn shapeless(
        ingredients: Vec<Ingredient>,
        result: ItemStack,
    ) -> Result<Self, RecipeError> {
        if !(1..=Self::MAX_INGREDIENTS).contains(&ingredients.len()) {
            return Err(RecipeError::IngredientCount(ingredients.len()));
        }
        Self::checked(Shape::Shapeless(ingredients), result)
    }

    /// The recipe once its ingredients and result are checked.
    fn checked(shape: Shape, result: ItemStack) -> Result<Self, RecipeError> {
        let max = result.item.max_stack_size();
        if !(1..=max).contains(&result.count) {
            return Err(RecipeError::ResultCount {
                count: result.count,
                max,
            });
        }
        let empty = match &shape {
            Shape::Shaped { cells, .. } => {
                cells.iter().flatten().any(Ingredient::is_empty)
            },
            Shape::Shapeless(ingredients) => {
                ingredients.iter().any(Ingredient::is_empty)
            },
        };
        if empty {
            return Err(RecipeError::EmptyIngredient);
        }
        Ok(Self { shape, result })
    }

    /// Whether the trimmed `input` crafts this recipe. A shaped pattern must cover it cell
    /// for cell, as drawn or mirrored left to right; a shapeless list must pair each item
    /// with its own ingredient.
    fn matches(&self, input: &Input) -> bool {
        match &self.shape {
            Shape::Shaped { width, cells } => {
                let fits = |mirrored: bool| {
                    input.cells.iter().enumerate().all(|(i, stack)| {
                        let (row, column) = (i / width, i % width);
                        let column =
                            if mirrored { width - 1 - column } else { column };
                        match (cells.get(row * width + column), stack) {
                            (Some(None), None) => true,
                            (Some(Some(ingredient)), Some(stack)) => {
                                ingredient.test(*stack)
                            },
                            _ => false,
                        }
                    })
                };
                input.width == *width
                    && input.cells.len() == cells.len()
                    && (fits(false) || fits(true))
            },
            Shape::Shapeless(ingredients) => {
                input.item_count == ingredients.len()
                    && Pairing::new(ingredients)
                        .pair(input.cells.iter().flatten(), 0)
            },
        }
    }
}

/// The backtracking search pairing a shapeless recipe's ingredients with grid items. It
/// clones only the iterator over the grid; with nine ingredients at most, every subset of
/// used ingredients fits in a fixed table on the stack.
struct Pairing<'a> {
    ingredients: &'a [Ingredient],
    /// Subsets of used ingredients already tried, indexed by their bits.
    visited: [bool; 1 << Recipe::MAX_INGREDIENTS],
}

impl<'a> Pairing<'a> {
    /// A fresh search over `ingredients`.
    fn new(ingredients: &'a [Ingredient]) -> Self {
        Self {
            ingredients,
            visited: [false; 1 << Recipe::MAX_INGREDIENTS],
        }
    }

    /// Whether every one of `items` can take a different ingredient not yet in `used`, a bit
    /// per ingredient, trying each in turn like vanilla `StackedContents`. Items are paired
    /// in order, so `used` alone says which remain. Visiting each subset once bounds the
    /// search by the 2⁹ sets instead of the 9! orderings.
    fn pair<'b>(
        &mut self,
        mut items: impl Iterator<Item = &'b ItemStack> + Clone,
        used: usize,
    ) -> bool {
        let Some(first) = items.next() else {
            return true;
        };
        let seen = self
            .visited
            .get_mut(used)
            .expect("used holds one bit per ingredient, at most nine");
        if *seen {
            return false;
        }
        *seen = true;
        let ingredients = self.ingredients;
        ingredients.iter().enumerate().any(|(index, ingredient)| {
            let bit = 1 << index;
            used & bit == 0
                && ingredient.test(*first)
                && self.pair(items.clone(), used | bit)
        })
    }
}

/// A crafting grid trimmed to the bounding box of its occupied cells, like vanilla
/// `CraftingInput.ofPositioned`.
struct Input {
    width: usize,
    /// Number of occupied cells before or after trimming.
    item_count: usize,
    /// Row by row.
    cells: Vec<Option<ItemStack>>,
}

impl Input {
    /// Trims `grid`, rows of `width` cells; `None` for an empty grid.
    fn trimmed(grid: &[Option<ItemStack>], width: usize) -> Option<Self> {
        let mut occupied = grid
            .iter()
            .enumerate()
            .filter(|(_, stack)| stack.is_some())
            .map(|(i, _)| (i / width, i % width));
        let (top, first_column) = occupied.next()?;
        let (mut bottom, mut left, mut right) =
            (top, first_column, first_column);
        let mut item_count = 1;
        // The cells arrive in row order, so the last occupied row is the bottom edge.
        for (row, column) in occupied {
            bottom = row;
            left = left.min(column);
            right = right.max(column);
            item_count += 1;
        }
        Some(Self {
            width: right - left + 1,
            item_count,
            cells: (top..=bottom)
                .flat_map(|row| {
                    (left..=right).map(move |column| {
                        grid.get(row * width + column).copied().flatten()
                    })
                })
                .collect(),
        })
    }
}

/// A furnace recipe, like vanilla `SmeltingRecipe`: one ingredient cooks into one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Smelting {
    ingredient: Ingredient,
    result: Item,
    cooking_time: u32,
}

impl Smelting {
    /// Vanilla `smelting`: `ingredient` cooks into one `result` in `cooking_time` game ticks.
    ///
    /// # Errors
    /// The ingredient accepts nothing or the cooking time is zero, which would never finish.
    pub fn new(
        ingredient: Ingredient,
        result: Item,
        cooking_time: u32,
    ) -> Result<Self, RecipeError> {
        if ingredient.is_empty() {
            return Err(RecipeError::EmptyIngredient);
        }
        if cooking_time == 0 {
            return Err(RecipeError::CookingTime);
        }
        Ok(Self {
            ingredient,
            result,
            cooking_time,
        })
    }

    /// The one item a finished cook makes.
    #[must_use]
    pub const fn result(&self) -> ItemStack {
        ItemStack::new(self.result, 1)
    }

    /// Game ticks one item takes to cook.
    #[must_use]
    pub const fn cooking_time(&self) -> u32 {
        self.cooking_time
    }
}

/// Every recipe of the content pack in id order, and the furnace fuels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecipeBook {
    crafting: Vec<Recipe>,
    smelting: Vec<Smelting>,
    /// Game ticks one item burns, by item id, like vanilla `FuelValues`.
    fuels: BTreeMap<u16, u32>,
}

impl FromIterator<Recipe> for RecipeBook {
    /// Collects crafting recipes in the order matches are tried.
    fn from_iter<I: IntoIterator<Item = Recipe>>(recipes: I) -> Self {
        Self {
            crafting: recipes.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl RecipeBook {
    /// What `grid`, rows of `width` cells, crafts: the result of the first matching recipe,
    /// like vanilla `RecipeManager.getRecipeFor`.
    #[must_use]
    pub fn craft(
        &self,
        grid: &[Option<ItemStack>],
        width: usize,
    ) -> Option<ItemStack> {
        let input = Input::trimmed(grid, width)?;
        self.crafting
            .iter()
            .find(|recipe| recipe.matches(&input))
            .map(|recipe| recipe.result)
    }

    /// The same book with `recipes` as its smelting recipes, matched in this order.
    #[must_use]
    pub fn with_smelting(
        mut self,
        recipes: impl IntoIterator<Item = Smelting>,
    ) -> Self {
        self.smelting = recipes.into_iter().collect();
        self
    }

    /// The same book with `fuels`, game ticks by item id, as its fuels; a later entry for
    /// an item replaces an earlier one.
    #[must_use]
    pub fn with_fuels(
        mut self,
        fuels: impl IntoIterator<Item = (u16, u32)>,
    ) -> Self {
        self.fuels = fuels.into_iter().collect();
        self
    }

    /// The smelting recipe that cooks `stack`: the first that accepts it, like vanilla
    /// `RecipeManager.getRecipeFor`.
    #[must_use]
    pub fn smelting(&self, stack: ItemStack) -> Option<&Smelting> {
        self.smelting
            .iter()
            .find(|recipe| recipe.ingredient.test(stack))
    }

    /// Game ticks one `item` burns in a furnace; `None` for an item that is no fuel.
    #[must_use]
    pub fn burn_time(&self, item: Item) -> Option<u32> {
        self.fuels.get(&item.id()).copied()
    }

    /// Number of crafting and smelting recipes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.crafting.len() + self.smelting.len()
    }

    /// Whether the book holds no recipe.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
