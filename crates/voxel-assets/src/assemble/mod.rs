//! Parses gameplay rules for both the simulation and the client pack loader.

#[cfg(feature = "client")]
mod client;

#[cfg(feature = "client")]
pub(crate) use client::{ContentAssets, LoadStatus};

use std::collections::{BTreeMap, HashMap};
use std::{fs, path::Path, sync::Arc};

use typed_builder::TypedBuilder;
use voxel_block::{
    BlockDataFile, BlockStateFile, FuelMapFile, ItemDataFile, ModelFile,
    ModelResolver, RecipeFile, RegistryBuilder, ResourceLocation, TagFile,
    TextureRef, TextureTable,
};

use crate::items::{ItemBaker, ItemRegistry};
use crate::path::ContentKind;
use crate::recipes::RecipeResolver;
use crate::{
    Blocks, ContentError, ContentRules, GameplayHash, Hotbar, Items,
    OpaqueTexels, Recipes, WorldgenSettings,
};

/// Content files parsed from the pack, by id.
#[derive(TypedBuilder)]
struct RuleFiles {
    /// File enumeration is asynchronous on the client. Reduce the digests
    /// in the same deterministic order as the headless loader.
    #[builder(default)]
    hashes: BTreeMap<(&'static str, ResourceLocation), blake3::Hash>,
    #[builder(default)]
    states: BTreeMap<ResourceLocation, BlockStateFile>,
    #[builder(default)]
    data: BTreeMap<ResourceLocation, BlockDataFile>,
    /// Items that are not blocks, by id.
    #[builder(default)]
    items: BTreeMap<ResourceLocation, ItemDataFile>,
    #[builder(default)]
    models: HashMap<ResourceLocation, ModelFile>,
    #[builder(default)]
    tags: BTreeMap<ResourceLocation, TagFile>,
    #[builder(default)]
    item_tags: BTreeMap<ResourceLocation, TagFile>,
    /// Crafting and smelting recipes, matched in id order.
    #[builder(default)]
    recipes: BTreeMap<ResourceLocation, RecipeFile>,
    /// Furnace fuel maps by namespace, merged in id order.
    #[builder(default)]
    fuels: BTreeMap<ResourceLocation, FuelMapFile>,
    #[builder(default)]
    worldgen: Option<String>,
    #[builder(default)]
    hotbar: Option<Vec<ResourceLocation>>,
}

impl RuleFiles {
    /// Parses one JSON file of `kind` into its table.
    ///
    /// Worldgen and hotbar files count only in the default namespace.
    fn parse(
        &mut self,
        kind: ContentKind,
        id: ResourceLocation,
        text: &str,
    ) -> Result<(), serde_json::Error> {
        let default_ns = id.namespace() == ResourceLocation::DEFAULT_NAMESPACE;
        // Preserve array order and recipe IDs. Sort JSON object keys so a
        // formatting change cannot invalidate an otherwise identical pack.
        let domain = match kind {
            ContentKind::BlockData => Some("block"),
            ContentKind::ItemData => Some("item"),
            ContentKind::Tag => Some("block-tag"),
            ContentKind::ItemTag => Some("item-tag"),
            ContentKind::Recipe => Some("recipe"),
            ContentKind::Fuels => Some("fuel"),
            _ => None,
        };
        if let Some(domain) = domain {
            let mut value: serde_json::Value = serde_json::from_str(text)?;
            if kind == ContentKind::BlockData
                && let Some(data) = value.as_object_mut()
            {
                data.remove("tints");
                data.remove("biome_tint");
            }
            value.sort_all_objects();
            self.hashes.insert(
                (domain, id.clone()),
                blake3::hash(value.to_string().as_bytes()),
            );
        }
        match kind {
            ContentKind::BlockState => {
                self.states.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::BlockData => {
                self.data.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::ItemData => {
                self.items.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Model => {
                self.models.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Tag => {
                self.tags.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::ItemTag => {
                self.item_tags.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Recipe => {
                self.recipes.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Fuels => {
                self.fuels.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Worldgen if default_ns => {
                // Validate JSON here. The world compiles the settings against its block registry.
                serde_json::from_str::<serde::de::IgnoredAny>(text)?;
                self.worldgen = Some(text.to_owned());
            },
            ContentKind::Hotbar if default_ns => {
                self.hotbar = Some(serde_json::from_str(text)?);
            },
            ContentKind::Worldgen
            | ContentKind::Hotbar
            | ContentKind::McMeta
            | ContentKind::CompositeTexture
            | ContentKind::Lang
            | ContentKind::SoundEvents
            | ContentKind::SoundClip
            | ContentKind::Texture => {},
        }
        Ok(())
    }

    /// Resolves the gameplay tables in the same order for both content loading paths.
    fn assemble_rules(
        &mut self,
        textures: &TextureTable,
        fluid_textures: &TextureTable,
        opaque: Option<&OpaqueTexels>,
    ) -> Result<ContentRules, ContentError> {
        let registry = RegistryBuilder::builder()
            .states(&self.states)
            .data(&self.data)
            .models(&self.models)
            .textures(textures)
            .tags(&self.tags)
            .fluid_textures(Some(fluid_textures))
            .build()
            .build()?;

        let worldgen =
            self.worldgen.take().ok_or_else(|| ContentError::Load {
                path: format!(
                    "{}/data/{}/worldgen/settings.json",
                    ContentKind::ROOT,
                    ResourceLocation::DEFAULT_NAMESPACE
                ),
                reason: "missing".to_owned(),
            })?;
        let hotbar =
            Hotbar::resolve(self.hotbar.take().unwrap_or_default(), &registry)?;

        let baker = ItemBaker::builder()
            .resolver(ModelResolver {
                models: &self.models,
            })
            .table(textures)
            .opaque(opaque)
            .build();
        let generated = self
            .items
            .iter()
            .map(|(name, data)| {
                Ok((name.clone(), data.clone(), baker.model(name)?))
            })
            .collect::<Result<Vec<_>, ContentError>>()?;
        let items =
            ItemRegistry::build(&registry, baker.block_poses()?, generated)?;
        let resolver = RecipeResolver::new(&items, &self.item_tags)?;
        let recipes = resolver.book(&self.recipes, &self.fuels)?;

        let mut hash =
            blake3::Hasher::new_derive_key("Voxel Horizon gameplay files v1");
        for ((domain, id), digest) in &self.hashes {
            // Length prefixes separate both names even for nested namespaces.
            for field in [*domain, &id.to_string()] {
                hash.update(&(field.len() as u64).to_le_bytes());
                hash.update(field.as_bytes());
            }
            hash.update(digest.as_bytes());
        }
        Ok(ContentRules::builder()
            .gameplay(GameplayHash(hash.finalize()))
            .blocks(Blocks(Arc::new(registry)))
            .items(Items(Arc::new(items)))
            .recipes(Recipes(recipes))
            .worldgen(WorldgenSettings(worldgen.into()))
            .hotbar(hotbar)
            .build())
    }

    /// Reads rule JSON and records texture names without opening any presentation assets.
    fn collect_rules(
        &mut self,
        root: &Path,
        relative: &Path,
        textures: &mut TextureTable,
        fluids: &mut TextureTable,
    ) -> Result<(), ContentError> {
        let path = root.join(relative);
        let failed = |reason| ContentError::Load {
            path: path.display().to_string(),
            reason,
        };
        let mut entries = fs::read_dir(&path)
            .map_err(|err| failed(err.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| failed(err.to_string()))?;
        // Visit sibling paths in the same order regardless of filesystem enumeration.
        entries.sort_by_cached_key(|entry| entry.file_name());
        for entry in entries {
            let relative = relative.join(entry.file_name());
            let path = entry.path();
            let failed = |reason| ContentError::Load {
                path: path.display().to_string(),
                reason,
            };
            if entry
                .file_type()
                .map_err(|err| failed(err.to_string()))?
                .is_dir()
            {
                self.collect_rules(root, &relative, textures, fluids)?;
                continue;
            }
            let Some((kind, id)) = ContentKind::classify_rules(&relative)
                .map_err(|err| failed(err.to_string()))?
            else {
                continue;
            };
            match kind {
                // Geometry baking resolves texture references, but rules never sample a layer.
                ContentKind::Texture | ContentKind::CompositeTexture => {
                    let table = if kind == ContentKind::Texture
                        && id.path().starts_with("fluid/")
                    {
                        &mut *fluids
                    } else if kind == ContentKind::CompositeTexture
                        || id.path().starts_with("block/")
                        || id.path().starts_with("item/")
                    {
                        &mut *textures
                    } else {
                        continue;
                    };
                    table.0.insert(id, TextureRef { base_layer: 0 });
                },
                _ => {
                    let json = fs::read_to_string(&path)
                        .map_err(|err| failed(err.to_string()))?;
                    self.parse(kind, id, &json)
                        .map_err(|err| failed(err.to_string()))?;
                },
            }
        }
        Ok(())
    }
}

impl ContentRules {
    /// Loads gameplay rules from a pack's content directory without opening textures or audio.
    ///
    /// # Errors
    /// Returns an error on unreadable or invalid rules or unresolved model references.
    pub fn load_dir(content_root: &Path) -> Result<Self, ContentError> {
        tracing::info!("loading content rules from {}", content_root.display());
        let mut files = RuleFiles::builder().build();
        let mut textures = TextureTable::default();
        let mut fluids = TextureTable::default();
        let result = files
            .collect_rules(
                content_root,
                Path::new(""),
                &mut textures,
                &mut fluids,
            )
            .and_then(|()| files.assemble_rules(&textures, &fluids, None));
        match &result {
            Ok(rules) => tracing::info!(
                "loaded {} block states, {} items and {} recipes from {}",
                rules.blocks.0.state_count(),
                rules.items.0.iter().count(),
                rules.recipes.0.len(),
                content_root.display(),
            ),
            Err(err) => tracing::error!(
                "could not load content rules from {}: {}",
                content_root.display(),
                err,
            ),
        }
        result
    }
}
