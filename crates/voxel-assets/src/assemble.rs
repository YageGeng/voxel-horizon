//! Turns the loaded content pack into engine resources.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::asset::{LoadedFolder, RecursiveDependencyLoadState, UntypedHandle};
use bevy::ecs::system::SystemParam;
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;
use bevy::render::storage::ShaderBuffer;
use typed_builder::TypedBuilder;
use voxel_block::{
    BlockDataFile, BlockStateFile, CompositeTextureFile, FuelMapFile,
    ItemDataFile, KnappingFile, McMeta, ModelFile, ModelResolver, RecipeFile,
    RegistryBuilder, ResourceLocation, TagFile,
};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

use crate::content::{Content, ContentStats};
use crate::handles::LoadingHandles;
use crate::items::{ItemBaker, ItemRegistry};
use crate::path::ContentKind;
use crate::recipes::RecipeResolver;
use crate::sound::{SoundBank, SoundClip, SoundFile};
use crate::{
    BlockTextures, Blocks, ContentError, Generator, Hotbar, ItemIcons, Items,
    KnappingRecipes, OpaqueTexels, Recipes, TextAsset, TextureArrayBuilder,
    Translations, WorldSeed,
};

/// Progress of the content load.
pub(crate) enum LoadStatus {
    /// Some files are still loading.
    Loading,
    /// Every file loaded.
    Ready,
    /// A file failed to load.
    Failed(ContentError),
}

/// Content files parsed from the pack, by id.
#[derive(TypedBuilder)]
struct ContentFiles {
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
    /// Knapping recipes, listed in id order.
    #[builder(default)]
    knapping: BTreeMap<ResourceLocation, KnappingFile>,
    /// Furnace fuel maps by namespace, merged in id order.
    #[builder(default)]
    fuels: BTreeMap<ResourceLocation, FuelMapFile>,
    /// Image handles in id order, which fixes their texture array layers;
    /// the pixels stay in `Assets<Image>` until the array is built.
    #[builder(default)]
    textures: BTreeMap<ResourceLocation, Handle<Image>>,
    #[builder(default)]
    mcmeta: BTreeMap<ResourceLocation, McMeta>,
    /// Textures drawn from other textures once every image has loaded.
    #[builder(default)]
    composites: BTreeMap<ResourceLocation, CompositeTextureFile>,
    #[builder(default)]
    worldgen: Option<WorldgenConfig>,
    #[builder(default)]
    hotbar: Option<Vec<ResourceLocation>>,
    #[builder(default)]
    namespaces: BTreeSet<String>,
    /// Display strings by `<ns>:<locale>`, merged in this order so later namespaces win.
    #[builder(default)]
    lang: BTreeMap<ResourceLocation, BTreeMap<String, String>>,
    #[builder(default)]
    sound_files: BTreeMap<ResourceLocation, SoundFile>,
    #[builder(default)]
    sound_clips: BTreeMap<ResourceLocation, SoundClip>,
}

impl ContentFiles {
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
            ContentKind::Knapping => {
                self.knapping.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Fuels => {
                self.fuels.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::McMeta => {
                self.mcmeta.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::CompositeTexture => {
                self.composites.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Lang => {
                self.lang.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::SoundEvents => {
                self.sound_files.insert(id, serde_json::from_str(text)?);
            },
            ContentKind::Worldgen if default_ns => {
                self.worldgen = Some(serde_json::from_str(text)?);
            },
            ContentKind::Hotbar if default_ns => {
                self.hotbar = Some(serde_json::from_str(text)?);
            },
            ContentKind::Worldgen
            | ContentKind::Hotbar
            | ContentKind::SoundClip
            | ContentKind::Texture => {},
        }
        Ok(())
    }

    /// Texture metadata, warning once about animation fields this engine ignores.
    fn metadata(&self, id: &ResourceLocation) -> Option<&McMeta> {
        let meta = self.mcmeta.get(id)?;
        if let Some(anim) = &meta.animation
            && !anim.other.is_empty()
        {
            let fields: Vec<&str> =
                anim.other.keys().map(String::as_str).collect();
            tracing::warn!(
                "texture {}: ignoring unsupported animation fields: {}",
                id,
                fields.join(", ")
            );
        }
        Some(meta)
    }
}

/// Asset storages needed to assemble content.
#[derive(SystemParam)]
pub(crate) struct ContentAssets<'w> {
    seed: Option<Res<'w, WorldSeed>>,
    server: Res<'w, AssetServer>,
    folders: Res<'w, Assets<LoadedFolder>>,
    texts: Res<'w, Assets<TextAsset>>,
    shader_buffers: ResMut<'w, Assets<ShaderBuffer>>,
    images: ResMut<'w, Assets<Image>>,
    audio: Res<'w, Assets<AudioSource>>,
    /// The GPU, absent in headless apps (no layer check there).
    device: Option<Res<'w, RenderDevice>>,
}

impl ContentAssets<'_> {
    /// Load state of the content folder and everything in it.
    pub(crate) fn status(&self, handles: &LoadingHandles) -> LoadStatus {
        let id = handles.content.id().untyped();
        match self.server.recursive_dependency_load_state(id) {
            RecursiveDependencyLoadState::Failed(err) => {
                LoadStatus::Failed(ContentError::Load {
                    path: ContentKind::ROOT.to_owned(),
                    reason: err.to_string(),
                })
            },
            RecursiveDependencyLoadState::Loaded => LoadStatus::Ready,
            _ => LoadStatus::Loading,
        }
    }

    /// Asset path of `handle` for messages.
    fn path(&self, handle: &UntypedHandle) -> String {
        self.server
            .get_path(handle.id())
            .map_or_else(|| format!("{:?}", handle.id()), |p| p.to_string())
    }

    /// Parses every file of the content folder by its path.
    fn collect(
        &self,
        handles: &LoadingHandles,
    ) -> Result<ContentFiles, ContentError> {
        let mut files = ContentFiles::builder().build();
        let folder = self
            .folders
            .get(&handles.content)
            .map(|f| f.handles.as_slice())
            .unwrap_or_default();
        for handle in folder {
            let Some(asset_path) = self.server.get_path(handle.id()) else {
                continue;
            };
            let failed = |reason: String| ContentError::Load {
                path: self.path(handle),
                reason,
            };
            let Some((kind, id)) = ContentKind::classify(asset_path.path())
                .map_err(|e| failed(e.to_string()))?
            else {
                continue;
            };
            files.namespaces.insert(id.namespace().to_owned());
            if kind == ContentKind::SoundClip {
                let clip = handle.clone().try_typed::<AudioSource>().map_err(
                    |error| failed(format!("not an audio source: {error:?}")),
                )?;
                let source = self
                    .audio
                    .get(&clip)
                    .ok_or_else(|| failed("audio source not loaded".into()))?;
                // Bevy assumes AudioSource can be decoded. Report an invalid header at pack load instead.
                let clip = SoundClip::loaded(clip, source)
                    .map_err(|error| failed(error.to_string()))?;
                files.sound_clips.insert(id, clip);
                continue;
            }
            if kind == ContentKind::Texture {
                let image = handle
                    .clone()
                    .try_typed::<Image>()
                    .map_err(|_e| failed("not an image".to_owned()))?;
                files.textures.insert(id, image);
                continue;
            }
            let text = handle
                .clone()
                .try_typed::<TextAsset>()
                .ok()
                .and_then(|h| self.texts.get(&h))
                .ok_or_else(|| failed("not a text file".to_owned()))?;
            files
                .parse(kind, id, &text.text)
                .map_err(|e| failed(e.to_string()))?;
        }
        Ok(files)
    }

    /// Builds the registry, texture array, inventory icons, worldgen and hotbar.
    pub(crate) fn assemble(
        &mut self,
        handles: &LoadingHandles,
    ) -> Result<Content, ContentError> {
        let mut files = self.collect(handles)?;

        let sounds = SoundBank::from_files(
            std::mem::take(&mut files.sound_files),
            &files.sound_clips,
        )?;
        let mut array = TextureArrayBuilder::default();
        // Fluid textures keep their own edge: flowing water is twice the block edge, like vanilla's.
        let mut fluids = TextureArrayBuilder::default();
        let mut animated = 0;
        // Only block, item and fluid textures become layers; others, such as entity
        // atlases, are composite sources.
        for (id, handle) in &files.textures {
            let path = id.path();
            let target = if path.starts_with("fluid/") {
                &mut fluids
            } else if path.starts_with("block/") || path.starts_with("item/") {
                &mut array
            } else {
                continue;
            };
            let image =
                self.images.get(handle).ok_or_else(|| ContentError::Load {
                    path: id.to_string(),
                    reason: "image not loaded".to_owned(),
                })?;
            let meta = files.metadata(id);
            animated +=
                usize::from(meta.is_some_and(|m| m.animation.is_some()));
            target.push(id, image, meta)?;
        }
        for (id, file) in &files.composites {
            array.push_composite(id, file, |source| {
                files
                    .textures
                    .get(source)
                    .and_then(|handle| self.images.get(handle))
            })?;
        }
        tracing::info!(
            "built {} composite textures from unmodified sources",
            files.composites.len()
        );
        let built = array.finish();
        let fluid = fluids.finish();
        // Headless builds have no device limit but still need the packed-vertex cap.
        let device_limit = self.device.as_ref().map_or(u32::MAX, |device| {
            device.limits().max_texture_array_layers
        });
        built.check_layers(device_limit)?;
        fluid.check_layers(device_limit)?;
        let layers = built.image.texture_descriptor.size.depth_or_array_layers;

        let registry = RegistryBuilder::builder()
            .states(&files.states)
            .data(&files.data)
            .models(&files.models)
            .textures(&built.table)
            .tags(&files.tags)
            .fluid_textures(Some(&fluid.table))
            .build()
            .build()?;

        let mut worldgen =
            files.worldgen.take().ok_or_else(|| ContentError::Load {
                path: format!(
                    "{}/data/{}/worldgen/settings.json",
                    ContentKind::ROOT,
                    ResourceLocation::DEFAULT_NAMESPACE
                ),
                reason: "missing".to_owned(),
            })?;
        if let Some(seed) = &self.seed {
            worldgen.seed = seed.0;
        }
        // All seed-dependent noise and watersheds derive from this one configuration.
        let generator = TerrainGenerator::new(worldgen, &registry)?;
        let hotbar = Hotbar::resolve(
            files.hotbar.take().unwrap_or_default(),
            &registry,
        )?;

        // Read before the array's pixels move into the image asset.
        let opaque = OpaqueTexels::from(&built);
        let baker = ItemBaker::builder()
            .resolver(ModelResolver {
                models: &files.models,
            })
            .table(&built.table)
            .opaque(&opaque)
            .build();
        let generated = files
            .items
            .iter()
            .map(|(name, data)| {
                Ok((name.clone(), data.clone(), baker.model(name)?))
            })
            .collect::<Result<Vec<_>, ContentError>>()?;
        let items =
            ItemRegistry::build(&registry, baker.block_poses()?, generated)?;
        let resolver = RecipeResolver::new(&items, &files.item_tags)?;
        let recipes = resolver.book(&files.recipes, &files.fuels)?;
        let knapping = KnappingRecipes(resolver.knapping(&files.knapping)?);

        let mut translations = Translations::default();
        for (file, entries) in std::mem::take(&mut files.lang) {
            translations.merge(&file, entries);
        }
        let namespaces: Vec<&str> =
            files.namespaces.iter().map(String::as_str).collect();
        let stats = ContentStats::builder()
            .namespaces(namespaces.join(", "))
            .block_files(files.data.len())
            .item_files(files.items.len())
            .model_files(files.models.len())
            .textures(files.textures.len())
            .animated(animated)
            .tags(files.tags.len())
            .item_tags(files.item_tags.len())
            .recipes(recipes.len())
            .states(registry.state_count())
            .layers(layers as usize)
            .build();
        // Collected before the registry moves into its shared handle.
        let paints: Vec<u32> = registry
            .paints()
            .iter()
            .map(|paint| paint.packed())
            .collect();
        Ok(Content::builder()
            .icons(ItemIcons::bake(&registry, &items, &built, &mut self.images))
            .items(Items(Arc::new(items)))
            .recipes(Recipes(recipes))
            .knapping(knapping)
            .blocks(Blocks(Arc::new(registry)))
            .textures(
                BlockTextures::builder()
                    .array(self.images.add(built.image))
                    .layer_animations(built.animations.clone())
                    .animations(self.shader_buffers.add(ShaderBuffer::new(
                        built.animations,
                        RenderAssetUsages::RENDER_WORLD,
                    )))
                    .emission(self.shader_buffers.add(ShaderBuffer::new(
                        built.emissions,
                        RenderAssetUsages::RENDER_WORLD,
                    )))
                    .paints(self.shader_buffers.add(ShaderBuffer::new(
                        paints,
                        RenderAssetUsages::RENDER_WORLD,
                    )))
                    .table(built.table)
                    .opaque(opaque)
                    .fluid_array(self.images.add(fluid.image))
                    .fluid_animations(self.shader_buffers.add(
                        ShaderBuffer::new(
                            fluid.animations,
                            RenderAssetUsages::RENDER_WORLD,
                        ),
                    ))
                    .build(),
            )
            .worldgen(Generator(Arc::new(generator)))
            .hotbar(hotbar)
            .translations(translations)
            .sounds(sounds)
            .stats(stats)
            .build())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Language files hold only strings; anything else fails the pack like other content.
    #[test]
    fn language_values_must_be_strings() {
        let mut files = ContentFiles::builder().build();
        let id: ResourceLocation = "horizon:en_us".parse().unwrap();
        files
            .parse(ContentKind::Lang, id.clone(), r#"{"a": "A"}"#)
            .expect("string values parse");
        files
            .parse(ContentKind::Lang, id, r#"{"a": 1}"#)
            .expect_err("a number is not display text");
    }
}
