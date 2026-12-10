//! Knapping: a 10×10 stone flake chipped, cell by cell, down to a recipe's outline.

use crate::{Ingredient, ItemStack};

/// The cells a knapping recipe keeps, one bit per cell, row by row from the top-left:
/// cell `row * 10 + col`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KnappingPattern(u128);

/// What a flake of the ingredient becomes once every cell outside the pattern is knocked off.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KnappingRecipe {
    /// The stone that may be knapped, in both hands.
    pub ingredient: Ingredient,
    /// The cells to keep.
    pub pattern: KnappingPattern,
    /// What the finished flake becomes.
    pub result: ItemStack,
}

impl KnappingPattern {
    /// Cells along each edge of the flake.
    pub const SIZE: usize = 10;

    /// Reads ten rows of ten cells, `#` to keep and `_` to knock off.
    ///
    /// # Errors
    /// A reason when the rows are not 10×10 of `#` and `_`, or keep everything or nothing.
    pub fn parse(rows: &[String]) -> Result<Self, String> {
        if rows.len() != Self::SIZE {
            return Err(format!(
                "a pattern has {} rows, not {}",
                rows.len(),
                Self::SIZE
            ));
        }
        let mut keep = 0u128;
        for (row, line) in rows.iter().enumerate() {
            if line.chars().count() != Self::SIZE {
                return Err(format!(
                    "pattern row {row} is not {} cells wide",
                    Self::SIZE
                ));
            }
            for (col, cell) in line.chars().enumerate() {
                match cell {
                    '#' => keep |= 1 << (row * Self::SIZE + col),
                    '_' => {},
                    other => {
                        return Err(format!(
                            "pattern row {row} holds `{other}`, not `#` or `_`"
                        ));
                    },
                }
            }
        }
        let pattern = Self(keep);
        if keep == 0 || pattern.waste() == 0 {
            return Err("a pattern must keep some cells and knock off others"
                .to_owned());
        }
        Ok(pattern)
    }

    /// Every cell of the flake.
    const ALL: u128 = (1 << (Self::SIZE * Self::SIZE)) - 1;

    /// Whether the recipe keeps `cell`.
    #[must_use]
    pub const fn keeps(self, cell: usize) -> bool {
        cell < Self::SIZE * Self::SIZE && self.0 & (1 << cell) != 0
    }

    /// The cells to knock off.
    #[must_use]
    pub const fn waste(self) -> u128 {
        Self::ALL & !self.0
    }

    /// How many cells are still to knock off once those in `removed` are gone.
    #[must_use]
    pub const fn remaining(self, removed: u128) -> u32 {
        (self.waste() & !removed).count_ones()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Item;

    /// A pattern keeping only `keep`, written as rows.
    fn rows(keep: &[usize]) -> Vec<String> {
        (0..10)
            .map(|row| {
                (0..10)
                    .map(|col| {
                        if keep.contains(&(row * 10 + col)) {
                            '#'
                        } else {
                            '_'
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// `#` keeps a cell and `_` marks it for knocking off.
    #[test]
    fn parses_keep_and_waste() {
        let pattern = KnappingPattern::parse(&rows(&[0])).unwrap();
        assert!(pattern.keeps(0));
        assert!(!pattern.keeps(1));
        assert_eq!(pattern.waste().count_ones(), 99);
    }

    /// The count left falls as waste cells come off and reaches zero when all are gone.
    #[test]
    fn remaining_counts_down() {
        let pattern = KnappingPattern::parse(&rows(&[0])).unwrap();
        assert_eq!(pattern.remaining(0b1110), 96);
        assert_eq!(pattern.remaining(pattern.waste()), 0);
    }

    /// Only ten rows of ten `#` or `_`, with something kept and something to knock off.
    #[test]
    fn rejects_bad_patterns() {
        let mut short = rows(&[0]);
        short.pop();
        let mut long = rows(&[0]);
        long[3].push('_');
        let mut odd = rows(&[0]);
        odd[5] = "____x_____".into();
        let all: Vec<usize> = (0..100).collect();
        for bad in [short, long, odd, rows(&all), rows(&[])] {
            assert!(KnappingPattern::parse(&bad).is_err(), "{bad:?}");
        }
    }

    /// A recipe accepts the items of its ingredient.
    #[test]
    fn recipes_accept_their_ingredient() {
        let flint = Item::new(7, 64);
        let recipe = KnappingRecipe {
            ingredient: Ingredient::from(flint),
            pattern: KnappingPattern::parse(&rows(&[0])).unwrap(),
            result: ItemStack::new(Item::new(9, 16), 1),
        };
        assert!(recipe.ingredient.contains(flint));
        assert!(!recipe.ingredient.contains(Item::new(8, 64)));
    }
}
