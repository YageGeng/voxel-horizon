//! The pack's crafting and smelting recipes and furnace fuels, resolved against its items
//! and item tags.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use voxel_block::{
    FuelMapFile, IngredientFile, RecipeFile, RecipeResultFile,
    ResourceLocation, TagExpander, TagFile,
};
use voxel_inventory::{
    Ingredient, Item, ItemStack, Recipe, RecipeBook, Smelting,
};

use crate::{ContentError, ItemRegistry};
use voxel_core::AnimalKind;

/// Expanded item IDs with the first declared member retained as a discoverable hint.
#[derive(Clone, Debug, Default, bevy::prelude::Resource)]
pub struct AnimalFoods(BTreeMap<AnimalKind, Vec<u16>>);

impl AnimalFoods {
    /// Empty diets disable natural births for minimal content packs.
    pub fn diet(&self, kind: AnimalKind) -> &[u16] {
        self.0.get(&kind).map_or(&[], Vec::as_slice)
    }

    /// Use exact registry IDs for both leading and feeding.
    pub fn accepts(&self, kind: AnimalKind, item: u16) -> bool {
        self.diet(kind).contains(&item)
    }
}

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

    /// Reuse validated tag expansion, preserving the first nonempty source entry for the HUD.
    pub(crate) fn diets(
        &self,
        files: &BTreeMap<ResourceLocation, TagFile>,
    ) -> Result<AnimalFoods, ContentError> {
        let mut foods = AnimalFoods::default();
        for kind in AnimalKind::ALL {
            let path = format!("animal_food/{}", kind.name());
            let tag =
                Self::parse(&path).map_err(|reason| ContentError::Load {
                    path: path.clone(),
                    reason,
                })?;
            let Some(members) = self.tags.get(&tag) else {
                continue;
            };
            let mut ids: Vec<_> = members.iter().copied().collect();
            if ids.is_empty() {
                return Err(ContentError::Load {
                    path: tag.to_string(),
                    reason: "animal food tag must have at least one item"
                        .into(),
                });
            }
            // Expansion sorts by numeric ID, which would make tips depend on registry order.
            if let Some(file) = files.get(&tag) {
                for entry in &file.values {
                    if let voxel_block::TagEntry::Id(source) = entry
                        && let Some(first) = self
                            .items_named(source)
                            .map_err(|reason| ContentError::Load {
                                path: tag.to_string(),
                                reason,
                            })?
                            .first()
                        && let Some(index) =
                            ids.iter().position(|item| item == first)
                    {
                        ids.swap(0, index);
                        break;
                    }
                }
            }
            foods.0.insert(kind, ids);
        }
        Ok(foods)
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
        RecipeFile, RegistryBuilder, ResourceLocation, TagFile, TextureRef,
        TextureTable,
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
                r#"{"type":"horizon:crafting_shapeless","ingredients":["coal"],"result":{"id":"stick"}}"#,
                "unknown item `horizon:coal`",
            ),
            (
                r##"{"type":"horizon:crafting_shapeless","ingredients":["#horizon:ores"],"result":{"id":"stick"}}"##,
                "unknown item tag `#horizon:ores`",
            ),
            (
                r##"{"type":"horizon:crafting_shapeless","ingredients":[["log","#horizon:logs"]],"result":{"id":"stick"}}"##,
                "a list holds item ids, not tags",
            ),
            (
                r#"{"type":"horizon:crafting_shapeless","ingredients":["log"],"result":{"id":"coal"}}"#,
                "unknown result item `horizon:coal`",
            ),
            (
                r##"{"type":"horizon:crafting_shaped","pattern":["#x"],"key":{"#":"log"},"result":{"id":"stick"}}"##,
                "Pattern references symbol 'x' but it's not defined in the key",
            ),
            (
                r#"{"type":"horizon:smelting","ingredient":"log","result":{"id":"charcoal"},"cookingtime":0}"#,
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
}
