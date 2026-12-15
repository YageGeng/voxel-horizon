//! Assembles presentation assets alongside the shared gameplay rules.

use std::collections::{BTreeMap, BTreeSet};

use bevy::asset::RenderAssetUsages;
use bevy::asset::{LoadedFolder, RecursiveDependencyLoadState, UntypedHandle};
use bevy::ecs::system::SystemParam;
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;
use bevy::render::storage::ShaderBuffer;
use typed_builder::TypedBuilder;
use voxel_block::{
    BlockRegistry, CompositeTextureFile, McMeta, ResourceLocation,
};

use super::{RuleFiles, plants::PlantAtlas};
use crate::content::{Content, ContentStats};
use crate::handles::LoadingHandles;
use crate::path::ContentKind;
use crate::sound::{SoundBank, SoundClip, SoundFile};
use crate::{
    BlockTextures, ContentError, ItemIcons, OpaqueTexels, TextAsset,
    TextureArrayBuilder, Translations,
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
    /// Rules are parsed identically when loading the same pack without a client.
    #[builder(default = RuleFiles::builder().build())]
    rules: RuleFiles,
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
    /// Only packs declaring plant geometry need a volume atlas. Use the pack
    /// classifier so the lookup and its diagnostic always name the same file.
    fn plant_atlas(
        &self,
        registry: &BlockRegistry,
        items: &mut crate::ItemRegistry,
        images: &mut Assets<Image>,
    ) -> Result<Option<Handle<Image>>, ContentError> {
        if registry.plant_shapes().len() == 0 {
            return Ok(None);
        }
        let path = BlockTextures::PLANT_ATLAS;
        let (_, id) = ContentKind::classify(path.as_ref())
            .expect("valid plant atlas id")
            .expect("the plant atlas belongs to the content pack");
        let missing = || ContentError::Load {
            path: path.to_owned(),
            reason: "plant shapes declared without a loaded atlas".to_owned(),
        };
        let handle = self.textures.get(&id).ok_or_else(missing)?;
        let mut image = images.get_mut(handle).ok_or_else(missing)?;
        let mut atlas = PlantAtlas {
            registry,
            image: &mut image,
        };
        atlas.prepare()?;
        // All three item views must be built before the verified image leaves the CPU.
        items.install_plant_models(registry, |model| {
            atlas.representative(model)
        })?;
        Ok(Some(handle.clone()))
    }

    /// Parses one JSON file of `kind` into its table.
    fn parse(
        &mut self,
        kind: ContentKind,
        id: ResourceLocation,
        text: &str,
    ) -> Result<(), serde_json::Error> {
        match kind {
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
            _ => return self.rules.parse(kind, id, text),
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
        // Headless builds have no device limit but still need the packed-vertex cap.
        let device_limit = self.device.as_ref().map_or(u32::MAX, |device| {
            device.limits().max_texture_array_layers
        });
        // The optional leaf art can put the stock pack over WebGPU's 256-layer
        // limit. Only the default pack's foliage may share the original canopy.
        let leaves = files
            .rules
            .data
            .iter()
            .filter(|(name, block)| {
                name.namespace() == ResourceLocation::DEFAULT_NAMESPACE
                    && name.path().ends_with("_leaves")
                    && block.biome_tint == Some(voxel_block::BiomeTint::Foliage)
            })
            .map(|(name, _)| {
                ResourceLocation::new(
                    name.namespace(),
                    &format!("block/{}", name.path()),
                )
                .expect("valid block name")
            });
        array.share_stills_if_needed(
            device_limit,
            &"horizon:block/canopy".parse().expect("valid canopy id"),
            leaves,
        );
        let built = array.finish();
        let fluid = fluids.finish();
        built.check_layers(device_limit)?;
        fluid.check_layers(device_limit)?;
        let layers = built.image.texture_descriptor.size.depth_or_array_layers;

        // Read before the array's pixels move into the image asset.
        let opaque = OpaqueTexels::from(&built);
        let mut rules = files.rules.assemble_rules(
            &built.table,
            &fluid.table,
            Some(&opaque),
        )?;
        let registry = &rules.blocks.0;
        let plants = files.plant_atlas(
            registry,
            std::sync::Arc::get_mut(&mut rules.items.0)
                .expect("unpublished item registry"),
            &mut self.images,
        )?;
        let mut translations = Translations::default();
        for (file, entries) in std::mem::take(&mut files.lang) {
            translations.merge(&file, entries);
        }
        let namespaces: Vec<&str> =
            files.namespaces.iter().map(String::as_str).collect();
        let stats = ContentStats::builder()
            .namespaces(namespaces.join(", "))
            .block_files(files.rules.data.len())
            .item_files(files.rules.items.len())
            .model_files(files.rules.models.len())
            .textures(files.textures.len())
            .animated(animated)
            .tags(files.rules.tags.len())
            .item_tags(files.rules.item_tags.len())
            .recipes(rules.recipes.0.len())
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
            .icons(ItemIcons::bake(
                registry,
                &rules.items.0,
                &built,
                &mut self.images,
            ))
            .rules(rules)
            .textures(
                BlockTextures::builder()
                    .plants(plants)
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
            .translations(translations)
            .sounds(sounds)
            .stats(stats)
            .build())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing image must fail at load time, with the expected asset path.
    #[test]
    fn declared_plants_require_their_atlas_on_clients() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let rules =
            crate::ContentRules::load_dir(&root.join("../../assets/content"))
                .unwrap();
        let error = ContentFiles::builder()
            .build()
            // The missing image must fail before any item mesh can be installed.
            .plant_atlas(&rules.blocks.0, &mut crate::ItemRegistry::default(), &mut Assets::default())
            .unwrap_err();
        assert!(matches!(error, ContentError::Load { path, .. }
            if path == BlockTextures::PLANT_ATLAS));
    }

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
