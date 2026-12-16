//! Parses gameplay rules for both the simulation and the client pack loader.

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
mod plants;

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
    /// Raw model bounds are shared with the server; colors and LODs stay client-side.
    #[builder(default)]
    plant_shapes: Vec<[u8; 6]>,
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
    /// Only the default namespace supplies worldgen, hotbar and plant shapes.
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
                // A display-only boundary mask cannot change gameplay identity.
                data.remove("biome_blend");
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
            ContentKind::PlantShapes if default_ns => {
                self.plant_shapes = serde_json::from_str(text)?;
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
            | ContentKind::PlantShapes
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

    /// Hash the same gameplay and picking data on clients and headless servers.
    fn gameplay_hash(
        &self,
        registry: &voxel_block::BlockRegistry,
        items: &ItemRegistry,
    ) -> GameplayHash {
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
        // Fingerprint the resolved pre-break table as well as the sorted recipe and
        // block files. A rule compiler change can alter the result without editing JSON.
        hash.update(b"harvest by state");
        for index in 0..registry.state_count() {
            let state = voxel_block::BlockId(index as u16);
            hash.update(
                &items
                    .block_drop(state)
                    .map_or(0, |item| item.id())
                    .to_le_bytes(),
            );
        }
        // Bind only pose-affecting data. Colors, animation strength and
        // display models can differ, but both peers must pick the same root.
        if !self.plant_shapes.is_empty() {
            hash.update(b"plant picking");
            hash.update(&(self.plant_shapes.len() as u64).to_le_bytes());
            hash.update(self.plant_shapes.as_flattened());
            for index in 0..registry.state_count() {
                let state = registry.state(voxel_block::BlockId(index as u16));
                hash.update(&[u8::from(state.snow_cover)]);
                let ranges = state.plant.map_or([None; 2], |plant| {
                    [Some(plant.normal), plant.snow]
                });
                for set in ranges {
                    hash.update(&[set.map_or(0, |s| s.count.get())]);
                    if let Some(s) = set {
                        hash.update(&s.first.to_le_bytes());
                    }
                }
            }
        }
        GameplayHash(hash.finalize())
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
            .plant_shapes(&self.plant_shapes)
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
        // Validate opt-in wildlife tags on the same path as recipes on both peers.
        let animal_foods = resolver.diets(&self.item_tags)?;
        let recipes = resolver.book(&self.recipes, &self.fuels)?;

        Ok(ContentRules::builder()
            .gameplay(self.gameplay_hash(&registry, &items))
            .blocks(Blocks(Arc::new(registry)))
            .items(Items(Arc::new(items)))
            .recipes(Recipes(recipes))
            .animal_foods(animal_foods)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply a single mutation to the same decoded, headless pack as the game server.
    fn assemble(
        change: impl FnOnce(&mut RuleFiles),
    ) -> Result<GameplayHash, ContentError> {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let mut files = RuleFiles::builder().build();
        let mut textures = TextureTable::default();
        let mut fluids = TextureTable::default();
        files.collect_rules(
            &root,
            Path::new(""),
            &mut textures,
            &mut fluids,
        )?;
        change(&mut files);
        files
            .assemble_rules(&textures, &fluids, None)
            .map(|rules| rules.gameplay)
    }

    /// Absence opts out, whereas malformed or empty diets must fail on both load paths.
    #[test]
    fn wildlife_food_tags_are_optional_but_validate_and_bind_the_handshake() {
        let original = assemble(|_| {}).unwrap();
        let name: ResourceLocation = "animal_food/sailbuck".parse().unwrap();
        for json in [
            r#"{"values":[]}"#,
            r##"{"values":["#horizon:animal_food/sailbuck"]}"##,
            r#"{"values":["horizon:unknown_plant"]}"#,
        ] {
            assemble(|files| {
                files
                    .parse(ContentKind::ItemTag, name.clone(), json)
                    .unwrap();
            })
            .expect_err("invalid wildlife diet");
        }
        let alternate = assemble(|files| {
            files
                .parse(
                    ContentKind::ItemTag,
                    name.clone(),
                    r#"{"values":["horizon:reed"]}"#,
                )
                .unwrap();
        })
        .unwrap();
        assert_ne!(original, alternate);
        assemble(|files| {
            files.item_tags.remove(&name);
        })
        .expect("absent diet disables the species");
    }

    /// A broad family opt-in, a hanging species and an unknown sprite must
    /// fail at pack load instead of silently expanding the set of water hosts.
    #[test]
    fn waterlogging_requires_individual_supported_volume_markers() {
        for invalid in [
            None,
            Some("Liana"),
            Some("UnknownWaterPlant"),
            Some("Seagrass"),
        ] {
            let error = assemble(|files| {
                let behavior = files
                    .data
                    .get_mut(&"veloren_flora".parse().unwrap())
                    .unwrap()
                    .behaviors
                    .as_mut()
                    .unwrap();
                match invalid {
                    None => behavior.waterloggable = true,
                    Some(name) => {
                        behavior.waterloggable_sprites.push(name.to_owned())
                    },
                }
            })
            .unwrap_err();
            assert!(error.to_string().contains("waterloggable"), "{error}");
        }
        // Removing the marker must change the gameplay handshake even though
        // the image, state names and generated species did not change.
        let changed=assemble(|files| {
            let source=r#"{"hardness":0,"solid":false,"render_layer":"cutout","behaviors":{"needs_support":true}}"#;
            files.parse(ContentKind::BlockData,"reed".parse().unwrap(),source).unwrap();
        }).unwrap();
        assert_ne!(assemble(|_| {}).unwrap(), changed);
    }

    /// Exact drops and recipe yields affect the handshake even when IDs stay fixed.
    #[test]
    fn harvest_rules_validate_selectors_and_bind_resolved_drops() {
        let original = assemble(|_| {}).unwrap();
        // Modify an already parsed rule to exercise the resolved table, independently of file hashes.
        let changed = assemble(|files| {
            files
                .data
                .get_mut(&"oak_log".parse().unwrap())
                .unwrap()
                .state_drops[0]
                .item = "birch_wood".parse().unwrap();
        });
        assert_ne!(original, changed.unwrap());
        let recipe = assemble(|files| {
            let name = "oak_wood".parse().unwrap();
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content/data/horizon/recipe/oak_wood.json");
            let mut value: serde_json::Value =
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            value["result"]["count"] = 2.into();
            files
                .parse(ContentKind::Recipe, name, &value.to_string())
                .unwrap();
        });
        assert_ne!(original, recipe.unwrap());
        assert!(
            assemble(|files| {
                let rules = &mut files
                    .data
                    .get_mut(&"oak_log".parse().unwrap())
                    .unwrap()
                    .state_drops;
                rules.push(rules[0].clone());
            })
            .unwrap_err()
            .to_string()
            .contains("duplicate drop selector")
        );
        assert!(
            assemble(|files| {
                files
                    .data
                    .get_mut(&"oak_log".parse().unwrap())
                    .unwrap()
                    .state_drops[0]
                    .when = "axis=missing".into();
            })
            .unwrap_err()
            .to_string()
            .contains("invalid exact drop selector")
        );
        assert!(
            assemble(|files| {
                files
                    .data
                    .get_mut(&"oak_log".parse().unwrap())
                    .unwrap()
                    .state_drops[0]
                    .item = "absent".parse().unwrap();
            })
            .unwrap_err()
            .to_string()
            .contains("unknown item")
        );
    }

    /// Mutate the decoded pack in memory so presentation and gameplay changes
    /// can be checked independently, without modifying a shipped asset.
    #[test]
    fn plant_picking_binds_geometry_but_not_cosmetics() {
        // Keep all mutations on the same parser and registry construction path.
        let hash = |change: fn(&mut RuleFiles)| assemble(change).unwrap();
        let reference = hash(|_| {});
        assert_eq!(
            reference,
            hash(|files| {
                let state = files
                    .states
                    .get_mut(&"horizon:veloren_flora".parse().unwrap())
                    .unwrap();
                let model = state.plants.get_mut("ShortGrass").unwrap();
                model.tint = None;
                model.normal.wind += 1;
            })
        );
        assert_ne!(
            reference,
            hash(|files| {
                files.plant_shapes.first_mut().unwrap()[4] += 1;
            })
        );
        assert_ne!(
            reference,
            hash(|files| {
                let state = files
                    .states
                    .get_mut(&"horizon:short_grass".parse().unwrap())
                    .unwrap();
                state.plants.get_mut("").unwrap().normal.first += 1;
            })
        );
        assert_ne!(
            reference,
            hash(|files| {
                let state = files
                    .states
                    .get_mut(&"horizon:snow".parse().unwrap())
                    .unwrap();
                state.snow_cover = !state.snow_cover;
            })
        );
    }
}
