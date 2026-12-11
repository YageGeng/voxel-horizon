//! Resources produced once content is assembled.

use std::sync::Arc;

#[cfg(feature = "client")]
use bevy::asset::Handle;
#[cfg(feature = "client")]
use bevy::image::Image;
use bevy::prelude::{Resource, World};
#[cfg(feature = "client")]
use bevy::render::storage::ShaderBuffer;
use typed_builder::TypedBuilder;
use voxel_block::{BlockRegistry, ResourceLocation};
use voxel_inventory::{Item, KnappingRecipe, RecipeBook};

use crate::ContentError;
use crate::items::ItemRegistry;
#[cfg(feature = "client")]
use crate::{ItemIcons, OpaqueTexels, Translations};
#[cfg(feature = "client")]
use voxel_block::TextureTable;

/// The shared block registry.
#[derive(Clone, Debug, Resource)]
pub struct Blocks(pub Arc<BlockRegistry>);

/// The shared item registry of the same content pack as [`Blocks`].
#[derive(Clone, Debug, Resource)]
pub struct Items(pub Arc<ItemRegistry>);

/// The crafting recipes of the same content pack as [`Items`], in id order.
#[derive(Clone, Debug, Default, Resource)]
pub struct Recipes(pub RecipeBook);

/// The knapping recipes of the same content pack as [`Items`], in id order.
#[derive(Clone, Debug, Default, Resource)]
pub struct KnappingRecipes(pub Vec<KnappingRecipe>);

impl KnappingRecipes {
    /// The recipes, with their indices, whose ingredient takes both what the main hand and
    /// what the off hand hold.
    pub fn for_hands(
        &self,
        main: Item,
        off: Item,
    ) -> impl Iterator<Item = (usize, &KnappingRecipe)> {
        self.0.iter().enumerate().filter(move |(_, recipe)| {
            recipe.ingredient.contains(main) && recipe.ingredient.contains(off)
        })
    }

    /// Whether some recipe takes what the main and the off hand hold; an empty hand allows none.
    #[must_use]
    pub fn allows(&self, (main, off): (Option<Item>, Option<Item>)) -> bool {
        main.zip(off).is_some_and(|(main, off)| {
            self.for_hands(main, off).next().is_some()
        })
    }
}

/// The block texture array, its per-layer animation table and the face paint palette.
#[derive(Clone, Debug, Resource, TypedBuilder)]
#[cfg(feature = "client")]
pub struct BlockTextures {
    /// Every block texture, one layer per texture or animation frame.
    pub array: Handle<Image>,
    /// `[frames, frame_ms]` per layer, read by the voxel shader.
    pub animations: Handle<ShaderBuffer>,
    /// `[strength, threshold]` per layer: how brightly a layer's bright texels glow.
    #[builder(default)]
    pub emission: Handle<ShaderBuffer>,
    /// Frame count and duration per texture layer for particle material tables.
    #[builder(default)]
    pub layer_animations: Vec<[u32; 2]>,
    /// Packed `FacePaint` entries indexed by a packed vertex's palette field.
    pub paints: Handle<ShaderBuffer>,
    /// Texture id to layer, for effects that sample the array outside block models.
    #[builder(default)]
    pub table: TextureTable,
    /// Base-level opacity of every layer, for effects that show single texels.
    #[builder(default)]
    pub opaque: OpaqueTexels,
    /// Flowing fluid surfaces: `fluid/` textures at twice the block edge, like vanilla's,
    /// kept apart from the block array.
    #[builder(default)]
    pub fluid_array: Handle<Image>,
    /// `[frames, frame_ms]` per fluid array layer.
    #[builder(default)]
    pub fluid_animations: Handle<ShaderBuffer>,
}

/// Raw terrain settings from the loaded content pack.
#[derive(Clone, Debug, Resource)]
// Integrated worlds share the immutable pack text during generator compilation.
pub struct WorldgenSettings(pub Arc<str>);

/// Block indices of the hotbar slots.
#[derive(Clone, Debug, Resource)]
pub struct Hotbar(pub Vec<u16>);

impl Hotbar {
    /// Most slots the hotbar can show (number keys 1-9).
    pub const SLOTS: usize = 9;

    /// Resolves block ids from `hotbar.json` in slot order.
    ///
    /// # Errors
    /// More than [`Hotbar::SLOTS`] entries, or an unknown block name.
    pub fn resolve(
        names: Vec<ResourceLocation>,
        registry: &BlockRegistry,
    ) -> Result<Self, ContentError> {
        if names.len() > Hotbar::SLOTS {
            return Err(ContentError::HotbarTooLong { len: names.len() });
        }
        names
            .into_iter()
            .map(|name| {
                registry
                    .block_by_id(&name)
                    .ok_or(ContentError::UnknownHotbarBlock { name })
            })
            .collect::<Result<_, _>>()
            .map(Hotbar)
    }
}

/// Why content loading failed; present only after a failure, for
/// error screens and diagnostics.
#[derive(Clone, Debug, Resource)]
pub struct ContentFailure(pub String);

/// File and texture counts of the assembled content, for logging.
#[derive(Clone, Debug, TypedBuilder)]
#[cfg(feature = "client")]
pub(crate) struct ContentStats {
    /// Namespaces found, comma separated.
    namespaces: String,
    block_files: usize,
    item_files: usize,
    model_files: usize,
    textures: usize,
    animated: usize,
    tags: usize,
    item_tags: usize,
    recipes: usize,
    states: usize,
    layers: usize,
}

#[cfg(feature = "client")]
impl std::fmt::Display for ContentStats {
    /// One-line summary for the "content loaded" log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "namespaces [{}]: {} blocks ({} states), {} other items, {} models, {} textures ({} animated) in {} array layers, {} block tags, {} item tags, {} recipes",
            self.namespaces,
            self.block_files,
            self.states,
            self.item_files,
            self.model_files,
            self.textures,
            self.animated,
            self.layers,
            self.tags,
            self.item_tags,
            self.recipes
        )
    }
}

/// Gameplay resources shared by the client and headless worlds.
#[derive(Debug, TypedBuilder)]
pub struct ContentRules {
    /// Block states, behavior and physical shapes.
    pub blocks: Blocks,
    /// Item definitions, tools and block drops.
    pub items: Items,
    /// Crafting, smelting and furnace fuel rules.
    pub recipes: Recipes,
    /// Knapping patterns and ingredients.
    pub knapping: KnappingRecipes,
    /// Settings to compile against the block registry.
    pub worldgen: WorldgenSettings,
    /// Initial hotbar block slots.
    pub hotbar: Hotbar,
}

impl ContentRules {
    /// Installs the rules into an ECS world without starting an asset server.
    pub fn insert(self, world: &mut World) {
        world.insert_resource(self.blocks);
        world.insert_resource(self.items);
        world.insert_resource(self.recipes);
        world.insert_resource(self.knapping);
        world.insert_resource(self.worldgen);
        world.insert_resource(self.hotbar);
    }
}

/// Everything assembled from content files.
#[derive(TypedBuilder)]
#[cfg(feature = "client")]
pub(crate) struct Content {
    pub(crate) rules: ContentRules,
    pub(crate) textures: BlockTextures,
    pub(crate) icons: ItemIcons,
    pub(crate) translations: Translations,
    pub(crate) sounds: crate::SoundBank,
    /// Counts for the load log.
    pub(crate) stats: ContentStats,
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, ModelFile, RegistryBuilder,
        ResourceLocation, TextureTable,
    };

    use super::*;
    use crate::ContentError;

    /// Id from `text`.
    fn id(text: &str) -> ResourceLocation {
        text.parse().unwrap()
    }

    /// A registry with two blocks, `dirt` and `stone`, without faces.
    fn registry() -> BlockRegistry {
        let id = |s: &str| s.parse::<ResourceLocation>().unwrap();
        let state = r#"{"variants":{"":{"model":"block/empty"}}}"#;
        let data = r#"{"solid":true,"render_layer":"opaque"}"#;
        let states: BTreeMap<_, _> = ["dirt", "stone"]
            .iter()
            .map(|n| (id(n), BlockStateFile::from_json(state).unwrap()))
            .collect();
        let data: BTreeMap<_, _> = ["dirt", "stone"]
            .iter()
            .map(|n| (id(n), BlockDataFile::from_json(data).unwrap()))
            .collect();
        let models = HashMap::from([(
            id("block/empty"),
            ModelFile::from_json(r#"{"elements":[]}"#).unwrap(),
        )]);
        RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&TextureTable::default())
            .tags(&BTreeMap::new())
            .build()
            .build()
            .unwrap()
    }

    #[test]
    fn hotbar_resolves_names_in_order() {
        let r = registry();
        let bar = Hotbar::resolve(vec![id("stone"), id("dirt")], &r).unwrap();
        assert_eq!(
            bar.0,
            vec![
                r.block_by_name("stone").unwrap(),
                r.block_by_name("dirt").unwrap()
            ]
        );
    }

    #[test]
    fn hotbar_rejects_unknown_block() {
        let err = Hotbar::resolve(vec![id("gold")], &registry()).unwrap_err();
        assert!(
            matches!(err, ContentError::UnknownHotbarBlock { ref name } if name.to_string() == "horizon:gold")
        );
    }

    #[test]
    fn hotbar_rejects_more_than_nine_slots() {
        let err =
            Hotbar::resolve(vec![id("dirt"); 10], &registry()).unwrap_err();
        assert_eq!(err.to_string(), "hotbar: 10 entries, at most 9 allowed");
    }
}
