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
use voxel_inventory::RecipeBook;

use crate::ContentError;
use crate::items::ItemRegistry;
#[cfg(feature = "client")]
use crate::{ItemIcons, OpaqueTexels, Translations};
#[cfg(feature = "client")]
use voxel_block::TextureTable;

/// The shared block registry.
#[derive(Clone, Debug, Resource)]
pub struct Blocks(pub Arc<BlockRegistry>);

/// Canonical gameplay files from the loaded pack, excluding client presentation.
#[derive(Clone, Copy, Debug, Resource, PartialEq, Eq)]
pub struct GameplayHash(pub(crate) blake3::Hash);

impl GameplayHash {
    /// Compare active terrain and gameplay rules when connecting to a server.
    /// The server supplies the seed and near-field tints. The BLAKE3 context
    /// identifies this digest independently of the world save format.
    #[must_use]
    pub fn for_world(self, settings: &WorldgenSettings) -> [u8; 32] {
        let mut hash = blake3::Hasher::new_derive_key(
            "Voxel Horizon gameplay and terrain v1",
        );
        hash.update(self.0.as_bytes());
        // Settings can be overridden after pack loading, for example for a
        // flat arena. Never reuse a digest of the original settings here.
        match serde_json::from_str::<serde_json::Value>(&settings.0) {
            Ok(mut value) => {
                if let Some(object) = value.as_object_mut() {
                    object.remove("seed");
                    object.remove("biome_colors");
                }
                value.sort_all_objects();
                hash.update(value.to_string().as_bytes());
            },
            Err(error) => {
                // The world loader reports malformed overrides at startup.
                // Keep invalid documents distinct even before compilation.
                tracing::warn!(
                    "cannot normalize world generation rules for the handshake: {error}"
                );
                hash.update(settings.0.as_bytes());
            },
        }
        *hash.finalize().as_bytes()
    }
}

/// The shared item registry of the same content pack as [`Blocks`].
#[derive(Clone, Debug, Resource)]
pub struct Items(pub Arc<ItemRegistry>);

/// The crafting recipes of the same content pack as [`Items`], in id order.
#[derive(Clone, Debug, Default, Resource)]
pub struct Recipes(pub RecipeBook);

/// The block texture array, its per-layer animation table and the face paint palette.
#[derive(Clone, Debug, Resource, TypedBuilder)]
#[cfg(feature = "client")]
pub struct BlockTextures {
    /// Validated linear atlas, only present in packs with volume plants.
    #[builder(default)]
    pub plants: Option<Handle<Image>>,
    /// First physical page of the logical block and item texture array.
    pub array: Handle<Image>,
    /// Remaining pages share a second ordinary array binding on limited devices.
    #[builder(default)]
    pub extra_array: Option<Handle<Image>>,
    /// `[frames, frame_ms]` per layer, read by the voxel shader.
    pub animations: Handle<ShaderBuffer>,
    /// `[strength, threshold]` per layer: how brightly a layer's bright texels glow.
    #[builder(default)]
    pub emission: Handle<ShaderBuffer>,
    /// Frame count and duration per texture layer for particle material tables.
    #[builder(default)]
    pub layer_animations: Vec<[u32; 2]>,
    /// Ground colors in logical layer order. Animated layers share the
    /// cycle mean so distant terrain does not freeze on the first frame.
    #[builder(default)]
    pub layer_albedos: Arc<[[u8; 3]]>,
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

#[cfg(feature = "client")]
impl BlockTextures {
    /// Kept outside the block and item arrays, even in a headless content scan.
    pub const PLANT_ATLAS: &'static str =
        "content/assets/horizon/textures/plant_atlas.png";

    /// Reuse the first page when the pack fits, keeping the same bind group on every device.
    #[must_use]
    pub fn extra(&self) -> &Handle<Image> {
        self.extra_array.as_ref().unwrap_or(&self.array)
    }

    /// Resolve each optional grass top independently. A pack without turf or
    /// either decoration uses its authored top, including any original animation.
    #[must_use]
    pub fn turf_layers(&self) -> bevy::math::UVec4 {
        let layer = |path: &str| {
            self.table
                .get(&path.parse().ok()?)
                .map(|t| u32::from(t.base_layer))
        };
        let Some(plain) = layer("horizon:block/turf") else {
            return bevy::math::UVec4::ZERO;
        };
        let blades = layer("horizon:block/turf_top_blades").unwrap_or(plain);
        let tufts = layer("horizon:block/turf_top_tufts").unwrap_or(plain);
        bevy::math::UVec4::new(
            plain,
            blades,
            tufts,
            u32::from(blades != plain || tufts != plain),
        )
    }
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
    /// Identity of data files used for simulation and crafting.
    pub gameplay: GameplayHash,
    /// Block states, behavior and physical shapes.
    pub blocks: Blocks,
    /// Item definitions, tools and block drops.
    pub items: Items,
    /// Crafting, smelting and furnace fuel rules.
    pub recipes: Recipes,
    /// Compiled wildlife diets shared by integrated and dedicated servers.
    pub animal_foods: crate::AnimalFoods,
    /// Settings to compile against the block registry.
    pub worldgen: WorldgenSettings,
    /// Initial hotbar block slots.
    pub hotbar: Hotbar,
}

impl ContentRules {
    /// Installs the rules into an ECS world without starting an asset server.
    pub fn insert(self, world: &mut World) {
        world.insert_resource(self.gameplay);
        world.insert_resource(self.blocks);
        world.insert_resource(self.items);
        world.insert_resource(self.recipes);
        // Local hints must use the same expanded tags as the server.
        world.insert_resource(self.animal_foods);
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
