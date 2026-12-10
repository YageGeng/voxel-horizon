//! Vanilla furnace: fuel burns down tick by tick while the ingredient cooks into its result,
//! like `AbstractFurnaceBlockEntity.serverTick`.

use crate::{Container, ItemStack, RecipeBook, Smelting, TransferAmount};

/// A furnace's four counters, in game ticks, named like vanilla saved fields.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, typed_builder::TypedBuilder,
)]
pub struct FurnaceTimers {
    /// Ticks the current fuel still burns; the furnace is lit while this is positive.
    pub lit_time_remaining: u32,
    /// Ticks the current fuel burns in all, which scales the flame.
    pub lit_total_time: u32,
    /// Ticks the current ingredient has cooked.
    pub cooking_time_spent: u32,
    /// Ticks the current ingredient takes to cook.
    pub cooking_total_time: u32,
}

/// One placed furnace: its ingredient, fuel and result slots and its counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Furnace {
    /// Vanilla slot order: [`Self::INGREDIENT`], [`Self::FUEL`], [`Self::RESULT`].
    pub slots: Container<3>,
    pub timers: FurnaceTimers,
    /// The ingredient the cooking progress belongs to, as of the last tick.
    cooking: Option<ItemStack>,
}

impl Furnace {
    /// Slot of the item being cooked.
    pub const INGREDIENT: usize = 0;
    /// Slot of the fuel.
    pub const FUEL: usize = 1;
    /// Slot the cooked items collect in.
    pub const RESULT: usize = 2;
    /// Vanilla cooking time for an ingredient no recipe accepts.
    const DEFAULT_COOKING_TIME: u32 = 200;

    /// A furnace holding `slots` with `timers`, as when loading a saved one; its progress
    /// belongs to the ingredient it holds.
    #[must_use]
    pub fn new(slots: Container<3>, timers: FurnaceTimers) -> Self {
        Self {
            cooking: slots.stack(Self::INGREDIENT),
            slots,
            timers,
        }
    }

    /// Whether fuel is burning.
    #[must_use]
    pub const fn is_lit(&self) -> bool {
        self.timers.lit_time_remaining > 0
    }

    /// How much of the current fuel is left, 0 to 1, like vanilla `getLitProgress`.
    #[must_use]
    pub fn lit_progress(&self) -> f32 {
        let total = match self.timers.lit_total_time {
            0 => Self::DEFAULT_COOKING_TIME,
            total => total,
        };
        (self.timers.lit_time_remaining as f32 / total as f32).clamp(0., 1.)
    }

    /// How far the current ingredient has cooked, 0 to 1, like vanilla `getBurnProgress`.
    #[must_use]
    pub fn cooking_progress(&self) -> f32 {
        let FurnaceTimers {
            cooking_time_spent: spent,
            cooking_total_time: total,
            ..
        } = self.timers;
        if spent == 0 || total == 0 {
            return 0.;
        }
        (spent as f32 / total as f32).clamp(0., 1.)
    }

    /// One game tick of the vanilla `serverTick`: the fuel burns down, a fresh item lights the
    /// furnace when it is out and can cook, the ingredient cooks while lit, and the progress
    /// falls back two ticks at a time while it is out. Vanilla restarts the progress the moment
    /// the ingredient slot takes a different stack; this checks once a tick.
    pub fn tick(&mut self, recipes: &RecipeBook) {
        let ingredient = self.slots.stack(Self::INGREDIENT);
        let same = ingredient
            .zip(self.cooking)
            .is_some_and(|(now, before)| now.stacks_with(before));
        if !same {
            self.timers.cooking_total_time = self.cooking_time(recipes);
            self.timers.cooking_time_spent = 0;
        }
        if self.is_lit() {
            self.timers.lit_time_remaining -= 1;
        }
        let fuel = self.slots.stack(Self::FUEL);
        if self.is_lit() || fuel.is_some() && ingredient.is_some() {
            let recipe = ingredient
                .and_then(|stack| recipes.smelting(stack))
                .filter(|recipe| self.can_burn(recipe));
            if !self.is_lit()
                && recipe.is_some()
                && let Some(fuel) = fuel
            {
                let burn = recipes.burn_time(fuel.item).unwrap_or(0);
                self.timers.lit_time_remaining = burn;
                self.timers.lit_total_time = burn;
                if self.is_lit() {
                    self.slots.take(Self::FUEL, TransferAmount::One);
                }
            }
            match recipe {
                Some(recipe) if self.is_lit() => {
                    self.timers.cooking_time_spent += 1;
                    // At least, not exactly: a furnace saved before its first tick counted
                    // the ingredient's total holds a total of zero.
                    if self.timers.cooking_time_spent
                        >= self.timers.cooking_total_time
                    {
                        self.timers.cooking_time_spent = 0;
                        self.timers.cooking_total_time =
                            self.cooking_time(recipes);
                        self.burn(recipe);
                    }
                },
                _ => self.timers.cooking_time_spent = 0,
            }
        } else if self.timers.cooking_time_spent > 0 {
            self.timers.cooking_time_spent = self
                .timers
                .cooking_time_spent
                .saturating_sub(2)
                .min(self.timers.cooking_total_time);
        }
        self.cooking = self.slots.stack(Self::INGREDIENT);
    }

    /// Ticks the ingredient now in the furnace takes to cook.
    fn cooking_time(&self, recipes: &RecipeBook) -> u32 {
        self.slots
            .stack(Self::INGREDIENT)
            .and_then(|stack| recipes.smelting(stack))
            .map_or(Self::DEFAULT_COOKING_TIME, Smelting::cooking_time)
    }

    /// Vanilla `canBurn`: the result slot is empty, or holds the recipe's result with room.
    fn can_burn(&self, recipe: &Smelting) -> bool {
        self.slots.stack(Self::RESULT).is_none_or(|held| {
            held.stacks_with(recipe.result()) && !held.is_full()
        })
    }

    /// Vanilla `burn`: one result into the result slot for one ingredient.
    fn burn(&mut self, recipe: &Smelting) {
        let result = recipe.result();
        if let Some(cell) = self.slots.slots.get_mut(Self::RESULT) {
            *cell = Some(cell.map_or(result, |held| ItemStack {
                count: held.count + 1,
                ..held
            }));
        }
        self.slots.take(Self::INGREDIENT, TransferAmount::One);
    }
}

impl AsRef<[Option<ItemStack>]> for Furnace {
    /// The three slots in vanilla order, as spilled when the furnace breaks.
    fn as_ref(&self) -> &[Option<ItemStack>] {
        self.slots.as_ref()
    }
}
