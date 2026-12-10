//! The pack's crafting and smelting recipes and furnace fuels, resolved against its items
//! and item tags.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use voxel_block::{
    FuelMapFile, IngredientFile, KnappingFile, RecipeFile, RecipeResultFile,
    ResourceLocation, TagExpander, TagFile,
};
use voxel_inventory::{
    Ingredient, Item, ItemStack, KnappingPattern, KnappingRecipe, Recipe,
    RecipeBook, RecipeError, Smelting,
};

use crate::{ContentError, ItemRegistry};

/// Resolves recipe files against the pack's items and its expanded item tags.
pub(crate) struct RecipeResolver<'a> {
    items: &'a ItemRegistry,
    /// Item ids in every item tag, nested tags included.
    tags: BTreeMap<ResourceLocation, BTreeSet<u16>>,
}

impl<'a> RecipeResolver<'a> {
    /// Expands the item tag files `tags` against `items`.
    ///
    /// # Errors
    /// [`ContentError::ItemTags`] for tag cycles and entries naming unknown items or tags.
    pub(crate) fn new(
        items: &'a ItemRegistry,
        tags: &BTreeMap<ResourceLocation, TagFile>,
    ) -> Result<Self, ContentError> {
        let by_name: HashMap<ResourceLocation, u16> = items
            .iter()
            .map(|def| (def.name.clone(), def.item.id()))
            .collect();
        let tags = TagExpander::builder()
            .files(tags)
            .by_name(&by_name)
            .build()
            .expand()
            .map_err(ContentError::ItemTags)?;
        Ok(Self { items, tags })
    }

    /// Resolves every recipe file into a book matched in id order, with the fuels of
    /// `fuels` merged in id order.
    ///
    /// # Errors
    /// [`ContentError::Recipe`] for the first recipe naming an unknown item or tag, a tag
    /// inside an item list, or breaking the vanilla pattern, count and cooking time rules;
    /// [`ContentError::Fuels`] for a fuel map naming an unknown item or tag.
    pub(crate) fn book(
        &self,
        files: &BTreeMap<ResourceLocation, RecipeFile>,
        fuels: &BTreeMap<ResourceLocation, FuelMapFile>,
    ) -> Result<RecipeBook, ContentError> {
        let mut crafting = Vec::new();
        let mut smelting = Vec::new();
        for (id, file) in files {
            let bad = |reason| ContentError::recipe(id, reason);
            match file {
                RecipeFile::Smelting {
                    ingredient,
                    result,
                    cooking_time,
                } => smelting.push(
                    Smelting::new(
                        self.ingredient(ingredient).map_err(bad)?,
                        self.result_item(&result.id).map_err(bad)?,
                        *cooking_time,
                    )
                    .map_err(|err| bad(err.to_string()))?,
                ),
                _ => crafting.push(self.crafting(file).map_err(bad)?),
            }
        }
        let mut burn_times = Vec::new();
        for (map, file) in fuels {
            for (name, fuel) in &file.values {
                let items = self.items_named(name).map_err(|reason| {
                    ContentError::Fuels {
                        map: map.clone(),
                        reason,
                    }
                })?;
                burn_times.extend(
                    items.into_iter().map(|item| (item, fuel.burn_time)),
                );
            }
        }
        Ok(crafting
            .into_iter()
            .collect::<RecipeBook>()
            .with_smelting(smelting)
            .with_fuels(burn_times))
    }

    /// Resolves a crafting recipe file.
    fn crafting(&self, file: &RecipeFile) -> Result<Recipe, String> {
        let recipe = match file {
            RecipeFile::Shaped {
                pattern,
                key,
                result,
            } => {
                let key = key
                    .iter()
                    .map(|(symbol, ingredient)| {
                        Ok((symbol.as_str(), self.ingredient(ingredient)?))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Recipe::shaped(pattern, key, self.result(result)?)
            },
            RecipeFile::Shapeless {
                ingredients,
                result,
            } => Recipe::shapeless(
                ingredients
                    .iter()
                    .map(|ingredient| self.ingredient(ingredient))
                    .collect::<Result<_, _>>()?,
                self.result(result)?,
            ),
            RecipeFile::Smelting { .. } => {
                return Err("a smelting recipe does not craft".to_owned());
            },
        };
        recipe.map_err(|err| err.to_string())
    }

    /// One ingredient: an item, every item of a `#tag`, or any item of a list.
    fn ingredient(&self, file: &IngredientFile) -> Result<Ingredient, String> {
        match file {
            IngredientFile::One(text) => {
                self.items_named(text).map(Ingredient::from_iter)
            }
            IngredientFile::AnyOf(texts) => texts
                .iter()
                .map(|text| {
                    if text.starts_with('#') {
                        return Err(format!(
                            "item list entry `{text}`: a list holds item ids, not tags"
                        ));
                    }
                    self.item(text).map(Item::id)
                })
                .collect(),
        }
    }

    /// The ids of the item `text` names, or of every item in the tag `#` and an id names.
    fn items_named(&self, text: &str) -> Result<Vec<u16>, String> {
        let Some(tag) = text.strip_prefix('#') else {
            return self.item(text).map(|item| vec![item.id()]);
        };
        let tag = Self::parse(tag)?;
        let members = self
            .tags
            .get(&tag)
            .ok_or_else(|| format!("unknown item tag `#{tag}`"))?;
        Ok(members.iter().copied().collect())
    }

    /// Resolves every knapping file into a recipe, in id order.
    ///
    /// # Errors
    /// [`ContentError::Recipe`] for the first file naming an unknown item or tag, breaking
    /// the 10×10 pattern rules, accepting no hand item, or making more than its result stacks to.
    pub(crate) fn knapping(
        &self,
        files: &BTreeMap<ResourceLocation, KnappingFile>,
    ) -> Result<Vec<KnappingRecipe>, ContentError> {
        files
            .iter()
            .map(|(id, file)| {
                let bad = |reason| ContentError::recipe(id, reason);
                let result = self.result(&file.result).map_err(bad)?;
                if result.count == 0
                    || result.count > result.item.max_stack_size()
                {
                    return Err(bad(format!(
                        "makes {} of an item stacking to {}",
                        result.count,
                        result.item.max_stack_size()
                    )));
                }
                let ingredient =
                    self.ingredient(&file.ingredient).map_err(bad)?;
                if ingredient.is_empty() {
                    return Err(bad(RecipeError::EmptyIngredient.to_string()));
                }
                Ok(KnappingRecipe {
                    ingredient,
                    pattern: KnappingPattern::parse(&file.pattern)
                        .map_err(bad)?,
                    result,
                })
            })
            .collect()
    }

    /// What a crafting recipe makes.
    fn result(&self, file: &RecipeResultFile) -> Result<ItemStack, String> {
        Ok(ItemStack::new(self.result_item(&file.id)?, file.count))
    }

    /// The item a recipe makes.
    fn result_item(&self, id: &ResourceLocation) -> Result<Item, String> {
        self.items
            .by_name(id)
            .ok_or_else(|| format!("unknown result item `{id}`"))
    }

    /// The item named `text`.
    fn item(&self, text: &str) -> Result<Item, String> {
        let name = Self::parse(text)?;
        self.items
            .by_name(&name)
            .ok_or_else(|| format!("unknown item `{name}`"))
    }

    /// The id `text`.
    fn parse(text: &str) -> Result<ResourceLocation, String> {
        text.parse()
            .map_err(|err: voxel_block::LocationError| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use voxel_block::{
        FromJson, FuelMapFile, ItemDataFile, ItemDisplay, ItemModel,
        KnappingFile, RecipeFile, RegistryBuilder, ResourceLocation, TagFile,
        TextureRef, TextureTable,
    };
    use voxel_inventory::ItemStack;

    use super::*;

    /// Id from `text`.
    fn id(text: &str) -> ResourceLocation {
        text.parse().unwrap()
    }

    /// Items `log`, `birch_log`, `planks`, `stick` and `charcoal` without any block.
    fn items() -> ItemRegistry {
        let blocks = RegistryBuilder::builder()
            .states(&BTreeMap::new())
            .data(&BTreeMap::new())
            .models(&HashMap::new())
            .textures(&TextureTable::default())
            .tags(&BTreeMap::new())
            .build()
            .build()
            .unwrap();
        let model = ItemModel::generated(
            TextureRef { base_layer: 0 },
            16,
            |_| true,
            ItemDisplay::default(),
        );
        let generated = ["log", "birch_log", "planks", "stick", "charcoal"]
            .map(|name| (id(name), ItemDataFile::BLOCK, model.clone()));
        ItemRegistry::build(&blocks, ItemDisplay::default(), generated).unwrap()
    }

    /// `horizon:logs` holds both logs through a nested tag.
    fn tags() -> BTreeMap<ResourceLocation, TagFile> {
        BTreeMap::from([
            (
                id("logs"),
                TagFile::from_json(r##"{"values":["log","#horizon:birch"]}"##)
                    .unwrap(),
            ),
            (
                id("birch"),
                TagFile::from_json(r#"{"values":["birch_log"]}"#).unwrap(),
            ),
        ])
    }

    /// A book of the recipe written as `json`.
    fn book(
        items: &ItemRegistry,
        json: &str,
    ) -> Result<RecipeBook, ContentError> {
        RecipeResolver::new(items, &tags())?.book(
            &BTreeMap::from([(
                id("test"),
                RecipeFile::from_json(json).unwrap(),
            )]),
            &BTreeMap::new(),
        )
    }

    /// Item ids, nested tags and item lists all resolve to the items they name.
    #[test]
    fn ingredients_resolve_items_tags_and_lists() {
        let items = items();
        let stack = |name: &str, count| {
            Some(ItemStack::new(items.by_name(&id(name)).unwrap(), count))
        };
        let planks = book(
            &items,
            r##"{"type":"horizon:crafting_shapeless","ingredients":["#horizon:logs"],
                "result":{"id":"planks","count":4}}"##,
        )
        .unwrap();
        assert_eq!(
            planks.craft(&[stack("birch_log", 1)], 1),
            stack("planks", 4)
        );
        let sticks = book(
            &items,
            r##"{"type":"horizon:crafting_shaped","pattern":["#","#"],
                "key":{"#":["planks","log"]},"result":{"id":"stick"}}"##,
        )
        .unwrap();
        assert_eq!(
            sticks.craft(&[stack("log", 1), stack("planks", 1)], 1),
            stack("stick", 1)
        );
    }

    /// Smelting recipes cook their ingredient into one item, and fuel maps give every item of
    /// a tag its burn time, a direct entry winning over the tag's.
    #[test]
    fn smelting_and_fuels_resolve() {
        let items = items();
        let item = |name: &str| items.by_name(&id(name)).unwrap();
        let fuels = BTreeMap::from([(
            id("furnace_fuels"),
            FuelMapFile::from_json(
                r##"{"values":{"#horizon:logs":{"burn_time":300},"log":{"burn_time":10}}}"##,
            )
            .unwrap(),
        )]);
        let book = RecipeResolver::new(&items, &tags())
            .unwrap()
            .book(
                &BTreeMap::from([(
                    id("charcoal"),
                    RecipeFile::from_json(
                        r##"{"type":"horizon:smelting","ingredient":"#horizon:logs",
                            "result":{"id":"charcoal"},"cookingtime":100}"##,
                    )
                    .unwrap(),
                )]),
                &fuels,
            )
            .unwrap();
        let recipe = book
            .smelting(ItemStack::new(item("birch_log"), 3))
            .expect("birch smelts");
        assert_eq!(recipe.result(), ItemStack::new(item("charcoal"), 1));
        assert_eq!(recipe.cooking_time(), 100);
        assert_eq!(book.burn_time(item("birch_log")), Some(300));
        assert_eq!(book.burn_time(item("log")), Some(10));
        assert_eq!(book.burn_time(item("stick")), None);

        let bad = BTreeMap::from([(
            id("furnace_fuels"),
            FuelMapFile::from_json(r#"{"values":{"coal":{"burn_time":1600}}}"#)
                .unwrap(),
        )]);
        let err = RecipeResolver::new(&items, &tags())
            .unwrap()
            .book(&BTreeMap::new(), &bad)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "furnace fuels `horizon:furnace_fuels`: unknown item `horizon:coal`"
        );
    }

    /// Unknown names, a tag inside an item list and the vanilla pattern rules fail the load with
    /// the recipe's id.
    #[test]
    fn bad_recipes_name_the_recipe() {
        let items = items();
        for (json, reason) in [
            (
                r#"{"type":"crafting_shapeless","ingredients":["coal"],"result":{"id":"stick"}}"#,
                "unknown item `horizon:coal`",
            ),
            (
                r##"{"type":"crafting_shapeless","ingredients":["#horizon:ores"],"result":{"id":"stick"}}"##,
                "unknown item tag `#horizon:ores`",
            ),
            (
                r##"{"type":"crafting_shapeless","ingredients":[["log","#horizon:logs"]],"result":{"id":"stick"}}"##,
                "a list holds item ids, not tags",
            ),
            (
                r#"{"type":"crafting_shapeless","ingredients":["log"],"result":{"id":"coal"}}"#,
                "unknown result item `horizon:coal`",
            ),
            (
                r##"{"type":"crafting_shaped","pattern":["#x"],"key":{"#":"log"},"result":{"id":"stick"}}"##,
                "Pattern references symbol 'x' but it's not defined in the key",
            ),
            (
                r#"{"type":"smelting","ingredient":"log","result":{"id":"charcoal"},"cookingtime":0}"#,
                "cookingtime must be positive",
            ),
        ] {
            let err = book(&items, json).unwrap_err();
            assert!(
                matches!(&err, ContentError::Recipe { recipe, .. } if *recipe == id("test"))
                    && err.to_string().contains(reason),
                "{err}"
            );
        }
        let bad_tags = BTreeMap::from([(
            id("logs"),
            TagFile::from_json(r#"{"values":["coal"]}"#).unwrap(),
        )]);
        let err = RecipeResolver::new(&items, &bad_tags).err().unwrap();
        assert!(
            err.to_string().starts_with("item tags: tag `horizon:logs`"),
            "{err}"
        );
    }

    /// The knapping recipe written as `json`, with `flint` knappable through a tag.
    fn knapping(
        items: &ItemRegistry,
        json: &str,
    ) -> Result<Vec<voxel_inventory::KnappingRecipe>, ContentError> {
        let tags = BTreeMap::from([(
            id("knappable"),
            TagFile::from_json(r#"{"values":["charcoal"]}"#).unwrap(),
        )]);
        RecipeResolver::new(items, &tags)?.knapping(&BTreeMap::from([(
            id("blade"),
            KnappingFile::from_json(json).unwrap(),
        )]))
    }

    /// Ten rows keeping only the top-left cell.
    const CORNER: &str = r##"["#_________","__________","__________","__________","__________",
        "__________","__________","__________","__________","__________"]"##;

    /// A tag ingredient expands to its items, and the result is the named stack.
    #[test]
    fn knapping_recipes_resolve_tags() {
        let items = items();
        let item = |name: &str| items.by_name(&id(name)).unwrap();
        let recipes = knapping(
            &items,
            &format!(
                r##"{{"ingredient":"#horizon:knappable","pattern":{CORNER},
                    "result":{{"id":"stick","count":2}}}}"##
            ),
        )
        .unwrap();
        assert_eq!(recipes.len(), 1);
        assert!(recipes[0].ingredient.contains(item("charcoal")));
        assert!(!recipes[0].ingredient.contains(item("log")));
        assert_eq!(recipes[0].result, ItemStack::new(item("stick"), 2));
        assert!(recipes[0].pattern.keeps(0));
    }

    /// A recipe with no possible hand item must report its ID during content loading.
    #[test]
    fn knapping_rejects_empty_ingredients() {
        let items = items();
        let tags = BTreeMap::from([(
            id("empty"),
            TagFile::from_json(r#"{"values":[]}"#).unwrap(),
        )]);
        let resolver = RecipeResolver::new(&items, &tags).unwrap();
        for ingredient in ["[]", r##""#horizon:empty""##] {
            let json = format!(
                r#"{{"ingredient":{ingredient},"pattern":{CORNER},"result":{{"id":"stick"}}}}"#
            );
            let files = BTreeMap::from([(
                id("blade"),
                KnappingFile::from_json(&json).unwrap(),
            )]);
            let error = resolver.knapping(&files).unwrap_err().to_string();
            assert!(
                error.contains("horizon:blade")
                    && error.contains("accepts no item"),
                "{error}"
            );
        }
    }

    /// Unknown results, oversized stacks and broken patterns name the recipe.
    #[test]
    fn knapping_rejects_unknown_results_and_big_counts() {
        let items = items();
        for result in [r#"{"id":"missing"}"#, r#"{"id":"stick","count":65}"#] {
            let json = format!(
                r##"{{"ingredient":"#horizon:knappable","pattern":{CORNER},"result":{result}}}"##
            );
            let err = knapping(&items, &json).unwrap_err().to_string();
            assert!(err.contains("horizon:blade"), "{err}");
        }
        let bad = r##"{"ingredient":"charcoal","pattern":["#"],"result":{"id":"stick"}}"##;
        knapping(&items, bad).unwrap_err();
    }
}
