//! Turns loaded content assets into engine resources.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::asset::{LoadedFolder, RecursiveDependencyLoadState, UntypedAssetId};
use bevy::ecs::system::SystemParam;
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use voxel_block::{AnimFile, BlockFile, ModelFile, RegistryBuilder};
use voxel_worldgen::WorldgenIds;

use crate::content::{Content, ContentStats};
use crate::handles::LoadingHandles;
use crate::{
    AnimAsset, BlockAsset, BlockTextures, Blocks, ContentError, Hotbar,
    HotbarAsset, ModelAsset, TextureArrayBuilder, WorldgenAsset,
    WorldgenSettings,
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

/// Asset storages needed to assemble content.
#[derive(SystemParam)]
pub(crate) struct ContentAssets<'w> {
    server: Res<'w, AssetServer>,
    folders: Res<'w, Assets<LoadedFolder>>,
    blocks: Res<'w, Assets<BlockAsset>>,
    models: Res<'w, Assets<ModelAsset>>,
    anims: Res<'w, Assets<AnimAsset>>,
    worldgen: Res<'w, Assets<WorldgenAsset>>,
    hotbar: Res<'w, Assets<HotbarAsset>>,
    shader_buffers: ResMut<'w, Assets<ShaderBuffer>>,
    images: ResMut<'w, Assets<Image>>,
}

impl ContentAssets<'_> {
    /// Combined load state of every root handle and its dependencies.
    pub(crate) fn status(&self, handles: &LoadingHandles) -> LoadStatus {
        let mut ready = true;
        for id in handles.roots() {
            match self.server.recursive_dependency_load_state(id) {
                RecursiveDependencyLoadState::Failed(err) => {
                    return LoadStatus::Failed(ContentError::Load {
                        path: self.path(id),
                        reason: err.to_string(),
                    });
                }
                RecursiveDependencyLoadState::Loaded => {}
                _ => ready = false,
            }
        }
        if ready {
            LoadStatus::Ready
        } else {
            LoadStatus::Loading
        }
    }

    /// Asset path of `id` for messages.
    fn path(&self, id: UntypedAssetId) -> String {
        self.server
            .get_path(id)
            .map_or_else(|| format!("{id:?}"), |p| p.to_string())
    }

    /// Content name of an asset: its file name up to the first dot.
    fn stem(&self, id: UntypedAssetId) -> Option<String> {
        let path = self.server.get_path(id)?;
        let file = path.path().file_name()?.to_str()?;
        file.split('.').next().map(str::to_owned)
    }

    /// Typed assets of a folder by content name.
    fn folder<A: Asset + Clone>(
        &self,
        folder: &Handle<LoadedFolder>,
        assets: &Assets<A>,
    ) -> BTreeMap<String, A> {
        self.folders
            .get(folder)
            .map(|f| f.handles.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|h| {
                let typed = h.clone().try_typed::<A>().ok()?;
                Some((self.stem(h.id())?, assets.get(&typed)?.clone()))
            })
            .collect()
    }

    /// Builds the registry, texture array, worldgen and hotbar.
    pub(crate) fn assemble(
        &mut self,
        handles: &LoadingHandles,
    ) -> Result<Content, ContentError> {
        let blocks: BTreeMap<String, BlockFile> = self
            .folder(&handles.blocks, &self.blocks)
            .into_iter()
            .map(|(k, v)| (k, v.0))
            .collect();
        let models: HashMap<String, ModelFile> = self
            .folder(&handles.models, &self.models)
            .into_iter()
            .map(|(k, v)| (k, v.0))
            .collect();
        let anims: HashMap<String, AnimFile> = self
            .folder(&handles.textures, &self.anims)
            .into_iter()
            .map(|(k, v)| (k, v.0))
            .collect();
        let images = self.folder(&handles.textures, &self.images);

        let mut array = TextureArrayBuilder::default();
        for (name, image) in &images {
            array.push(name, image, anims.get(name))?;
        }
        let built = array.finish();
        let table = built.table;
        let layers = built.image.texture_descriptor.size.depth_or_array_layers;

        let registry = RegistryBuilder {
            blocks: &blocks,
            models: &models,
            textures: &table,
        }
        .build()?;

        let worldgen = self
            .worldgen
            .get(&handles.worldgen)
            .map(|w| w.0.clone())
            .ok_or_else(|| ContentError::Load {
                path: self.path(handles.worldgen.id().untyped()),
                reason: "not loaded".to_owned(),
            })?;
        // Fail at startup rather than when the first chunk generates.
        WorldgenIds::resolve(&worldgen.blocks, &worldgen.ores, &registry)?;

        let names = self
            .hotbar
            .get(&handles.hotbar)
            .map(|h| h.0.clone())
            .unwrap_or_default();
        let hotbar = Hotbar::resolve(names, &registry)?;

        let stats = ContentStats::builder()
            .block_files(blocks.len())
            .model_files(models.len())
            .textures(images.len())
            .animated(images.keys().filter(|n| anims.contains_key(*n)).count())
            .states(registry.state_count())
            .layers(layers as usize)
            .build();
        Ok(Content::builder()
            .blocks(Blocks(Arc::new(registry)))
            .textures(BlockTextures {
                array: self.images.add(built.image),
                animations: self.shader_buffers.add(ShaderBuffer::new(
                    built.animations,
                    RenderAssetUsages::RENDER_WORLD,
                )),
            })
            .worldgen(WorldgenSettings(Arc::new(worldgen)))
            .hotbar(hotbar)
            .stats(stats)
            .build())
    }
}
