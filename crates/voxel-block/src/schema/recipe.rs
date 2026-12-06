//! `data/<ns>/recipe/*.json`: Java's crafting recipes, with this engine's `horizon:` types.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::ResourceLocation;

/// A recipe file. Like Java, fields this engine does not read, such as `category` and
/// `group`, are ignored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum RecipeFile {
    /// Java's `crafting_shaped`: rows of key symbols, a space for an empty cell.
    #[serde(rename = "horizon:crafting_shaped", alias = "crafting_shaped")]
    Shaped {
        pattern: Vec<String>,
        key: BTreeMap<String, IngredientFile>,
        result: RecipeResultFile,
    },
    /// Java's `crafting_shapeless`: ingredients that may lie anywhere in the grid.
    #[serde(
        rename = "horizon:crafting_shapeless",
        alias = "crafting_shapeless"
    )]
    Shapeless {
        ingredients: Vec<IngredientFile>,
        result: RecipeResultFile,
    },
}

/// One recipe ingredient as written; the content loader resolves the ids.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum IngredientFile {
    /// An item id, or `#` and an item tag id.
    One(String),
    /// Any of these item ids; Java allows no tag here.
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
    /// Serde default for [`Self::count`], one item like Java.
    const fn one() -> u8 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// Both recipe types parse with Java's fields, ignore display-only ones, and default the
    /// result count to one.
    #[test]
    fn recipes_parse_like_java() {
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
        RecipeFile::from_json(
            r#"{"type":"horizon:smelting","result":{"id":"x"}}"#,
        )
        .expect_err("only crafting types exist");
    }
}
