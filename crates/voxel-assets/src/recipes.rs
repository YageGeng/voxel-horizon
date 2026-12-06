//! The pack's crafting recipes, resolved against its items and item tags.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use voxel_block::{
    IngredientFile, RecipeFile, RecipeResultFile, ResourceLocation,
    TagExpander, TagFile,
};
use voxel_inventory::{Ingredient, Item, ItemStack, Recipe, RecipeBook};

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

    /// Resolves every recipe file into a book matched in id order.
    ///
    /// # Errors
    /// [`ContentError::Recipe`] for the first recipe naming an unknown item or tag, a tag
    /// inside an item list, or breaking Java's pattern and count rules.
    pub(crate) fn book(
        &self,
        files: &BTreeMap<ResourceLocation, RecipeFile>,
    ) -> Result<RecipeBook, ContentError> {
        files
            .iter()
            .map(|(id, file)| self.recipe(id, file))
            .collect()
    }

    /// Resolves recipe `id`'s `file`.
    fn recipe(
        &self,
        id: &ResourceLocation,
        file: &RecipeFile,
    ) -> Result<Recipe, ContentError> {
        let recipe = match file {
            RecipeFile::Shaped {
                pattern,
                key,
                result,
            } => {
                let key = key
                    .iter()
                    .map(|(symbol, ingredient)| {
                        Ok((symbol.as_str(), self.ingredient(id, ingredient)?))
                    })
                    .collect::<Result<Vec<_>, ContentError>>()?;
                Recipe::shaped(pattern, key, self.result(id, result)?)
            }
            RecipeFile::Shapeless {
                ingredients,
                result,
            } => Recipe::shapeless(
                ingredients
                    .iter()
                    .map(|ingredient| self.ingredient(id, ingredient))
                    .collect::<Result<_, _>>()?,
                self.result(id, result)?,
            ),
        };
        recipe.map_err(|err| ContentError::recipe(id, err))
    }

    /// One ingredient of recipe `id`: an item, every item of a `#tag`, or any item of a list.
    fn ingredient(
        &self,
        id: &ResourceLocation,
        file: &IngredientFile,
    ) -> Result<Ingredient, ContentError> {
        match file {
            IngredientFile::One(text) => match text.strip_prefix('#') {
                Some(tag) => {
                    let tag = Self::parse(id, tag)?;
                    let members = self.tags.get(&tag).ok_or_else(|| {
                        ContentError::recipe(
                            id,
                            format_args!("unknown item tag `#{tag}`"),
                        )
                    })?;
                    Ok(members.iter().copied().collect())
                }
                None => self.item(id, text).map(Ingredient::from),
            },
            IngredientFile::AnyOf(texts) => texts
                .iter()
                .map(|text| {
                    if text.starts_with('#') {
                        return Err(ContentError::recipe(
                            id,
                            format_args!(
                                "item list entry `{text}`: a list holds item ids, not tags"
                            ),
                        ));
                    }
                    self.item(id, text).map(Item::id)
                })
                .collect(),
        }
    }

    /// What recipe `id` makes.
    fn result(
        &self,
        id: &ResourceLocation,
        file: &RecipeResultFile,
    ) -> Result<ItemStack, ContentError> {
        let item = self.items.by_name(&file.id).ok_or_else(|| {
            ContentError::recipe(
                id,
                format_args!("unknown result item `{}`", file.id),
            )
        })?;
        Ok(ItemStack::new(item, file.count))
    }

    /// The item named `text` in recipe `id`.
    fn item(
        &self,
        id: &ResourceLocation,
        text: &str,
    ) -> Result<Item, ContentError> {
        let name = Self::parse(id, text)?;
        self.items.by_name(&name).ok_or_else(|| {
            ContentError::recipe(id, format_args!("unknown item `{name}`"))
        })
    }

    /// The id `text` in recipe `id`.
    fn parse(
        id: &ResourceLocation,
        text: &str,
    ) -> Result<ResourceLocation, ContentError> {
        text.parse().map_err(|err| ContentError::recipe(id, err))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use voxel_block::{
        FromJson, ItemDataFile, ItemDisplay, ItemModel, RecipeFile,
        RegistryBuilder, ResourceLocation, TagFile, TextureRef, TextureTable,
    };
    use voxel_inventory::ItemStack;

    use super::*;

    /// Id from `text`.
    fn id(text: &str) -> ResourceLocation {
        text.parse().unwrap()
    }

    /// Items `log`, `birch_log`, `planks` and `stick` without any block.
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
        let generated = ["log", "birch_log", "planks", "stick"]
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
        RecipeResolver::new(items, &tags())?.book(&BTreeMap::from([(
            id("test"),
            RecipeFile::from_json(json).unwrap(),
        )]))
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

    /// Unknown names, a tag inside an item list and Java's pattern rules fail the load with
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
}
