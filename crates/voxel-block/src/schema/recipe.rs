//! `data/<ns>/recipe/*.json`: vanilla crafting and smelting recipes, with this engine's
//! `horizon:` types; `data/<ns>/knapping/*.json`, stone knapped by hand; and
//! `data/<ns>/data_maps/item/furnace_fuels.json`, the fuels that burn in a furnace.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::ResourceLocation;

/// A recipe file. Like vanilla, fields this engine does not read, such as `category` and
/// `group`, are ignored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum RecipeFile {
    /// Vanilla `crafting_shaped`: rows of key symbols, a space for an empty cell.
    #[serde(rename = "horizon:crafting_shaped", alias = "crafting_shaped")]
    Shaped {
        pattern: Vec<String>,
        key: BTreeMap<String, IngredientFile>,
        result: RecipeResultFile,
    },
    /// Vanilla `crafting_shapeless`: ingredients that may lie anywhere in the grid.
    #[serde(
        rename = "horizon:crafting_shapeless",
        alias = "crafting_shapeless"
    )]
    Shapeless {
        ingredients: Vec<IngredientFile>,
        result: RecipeResultFile,
    },
    /// Vanilla `smelting`: a furnace cooks one ingredient into one item in `cookingtime`
    /// game ticks. Vanilla `experience` is ignored; this engine has none.
    #[serde(rename = "horizon:smelting", alias = "smelting")]
    Smelting {
        ingredient: IngredientFile,
        result: SmeltingResultFile,
        #[serde(rename = "cookingtime", default = "RecipeFile::cooking_time")]
        cooking_time: u32,
    },
}

impl RecipeFile {
    /// Serde default for a smelting recipe's cooking time: 200 ticks, like vanilla furnace.
    const fn cooking_time() -> u32 {
        200
    }
}

/// What a smelting recipe makes: always one item, like vanilla single-item result.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SmeltingResultFile {
    pub id: ResourceLocation,
}

/// A fuel data map in NeoForge's format: item ids or `#` and an item tag id, each with the
/// game ticks one item burns.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FuelMapFile {
    pub values: BTreeMap<String, FuelFile>,
}

/// One fuel entry.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub struct FuelFile {
    pub burn_time: u32,
}

/// `data/<ns>/knapping/*.json`: a 10×10 flake knapped down to `pattern`, `#` kept and `_`
/// knocked off, from a stone `ingredient` held in both hands.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct KnappingFile {
    pub ingredient: IngredientFile,
    pub pattern: Vec<String>,
    pub result: RecipeResultFile,
}

/// One recipe ingredient as written; the content loader resolves the ids.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum IngredientFile {
    /// An item id, or `#` and an item tag id.
    One(String),
    /// Any of these item ids; vanilla allows no tag here.
    AnyOf(Vec<String>),
}

/// What a recipe makes.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RecipeResultFile {
    pub id: ResourceLocation,
    #[serde(default = "RecipeResultFile::one")]
    pub count: u8,
}

impl RecipeResultFile {
    /// Serde default for [`Self::count`], one item like vanilla.
    const fn one() -> u8 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// Every recipe type parses with the vanilla fields, ignores display-only ones, and defaults
    /// the result count to one and the cooking time to 200 ticks; fuel maps parse like
    /// NeoForge's.
    #[test]
    fn recipes_parse_like_vanilla() {
        let shaped = RecipeFile::from_json(
            r##"{"type":"horizon:crafting_shaped","category":"misc",
                "pattern":["#","#"],"key":{"#":"#horizon:planks"},
                "result":{"id":"horizon:stick","count":4}}"##,
        )
        .unwrap();
        let RecipeFile::Shaped {
            pattern,
            key,
            result,
        } = shaped
        else {
            panic!("shaped recipe parsed as {shaped:?}");
        };
        assert_eq!(pattern, ["#", "#"]);
        assert_eq!(key["#"], IngredientFile::One("#horizon:planks".into()));
        assert_eq!(result.count, 4);

        let shapeless = RecipeFile::from_json(
            r#"{"type":"crafting_shapeless","ingredients":[["log","birch_log"]],
                "result":{"id":"planks"}}"#,
        )
        .unwrap();
        assert!(matches!(
            shapeless,
            RecipeFile::Shapeless { ref ingredients, ref result }
                if ingredients.len() == 1 && result.count == 1
        ));
        let smelting = RecipeFile::from_json(
            r##"{"type":"smelting","ingredient":"#horizon:logs",
                "result":{"id":"charcoal"},"experience":0.15}"##,
        )
        .unwrap();
        assert!(matches!(
            smelting,
            RecipeFile::Smelting { ref result, cooking_time: 200, .. }
                if result.id.to_string() == "horizon:charcoal"
        ));
        RecipeFile::from_json(
            r#"{"type":"horizon:blasting","result":{"id":"x"}}"#,
        )
        .expect_err("blasting is not a recipe type here");
        let fuels = FuelMapFile::from_json(
            r##"{"values":{"coal":{"burn_time":1600},"#horizon:logs":{"burn_time":300}}}"##,
        )
        .unwrap();
        assert_eq!(fuels.values["coal"], FuelFile { burn_time: 1600 });
    }
}
