//! Resources produced once content is assembled.

use std::sync::Arc;

use bevy::asset::Handle;
use bevy::image::Image;
use bevy::prelude::Resource;
use bevy::render::storage::ShaderBuffer;
use typed_builder::TypedBuilder;
use voxel_block::BlockRegistry;
use voxel_worldgen::WorldgenConfig;

use crate::ContentError;

/// The shared block registry.
#[derive(Clone, Debug, Resource)]
pub struct Blocks(pub Arc<BlockRegistry>);

/// The block texture array and its per-layer animation table.
#[derive(Clone, Debug, Resource)]
pub struct BlockTextures {
    /// Every block texture, one layer per texture or animation frame.
    pub array: Handle<Image>,
    /// `[frames, frame_ms]` per layer, read by the voxel shader.
    pub animations: Handle<ShaderBuffer>,
}

/// Worldgen settings for new worlds.
#[derive(Clone, Debug, Resource)]
pub struct WorldgenSettings(pub Arc<WorldgenConfig>);

/// Block indices of the hotbar slots.
#[derive(Clone, Debug, Resource)]
pub struct Hotbar(pub Vec<u16>);

impl Hotbar {
    /// Most slots the hotbar can show (number keys 1-9).
    pub const SLOTS: usize = 9;

    /// Resolves block names from `hotbar.ron` in slot order.
    ///
    /// # Errors
    /// More than [`Hotbar::SLOTS`] entries, or an unknown block name.
    pub fn resolve(
        names: Vec<String>,
        registry: &BlockRegistry,
    ) -> Result<Self, ContentError> {
        if names.len() > Hotbar::SLOTS {
            return Err(ContentError::HotbarTooLong { len: names.len() });
        }
        names
            .into_iter()
            .map(|name| {
                registry
                    .block_by_name(&name)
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
#[derive(Clone, Copy, Debug, TypedBuilder)]
pub(crate) struct ContentStats {
    block_files: usize,
    model_files: usize,
    textures: usize,
    animated: usize,
    states: usize,
    layers: usize,
}

impl std::fmt::Display for ContentStats {
    /// One-line summary for the "content loaded" log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} block files ({} states), {} model files, {} textures ({} animated) in {} array layers",
            self.block_files,
            self.states,
            self.model_files,
            self.textures,
            self.animated,
            self.layers
        )
    }
}

/// Everything assembled from content files.
#[derive(Debug, TypedBuilder)]
pub(crate) struct Content {
    pub(crate) blocks: Blocks,
    pub(crate) textures: BlockTextures,
    pub(crate) worldgen: WorldgenSettings,
    pub(crate) hotbar: Hotbar,
    /// Counts for the load log.
    pub(crate) stats: ContentStats,
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use voxel_block::{
        BlockFile, FromRon, ModelFile, RegistryBuilder, TextureRef,
        TextureTable,
    };

    use super::*;
    use crate::ContentError;

    fn registry() -> BlockRegistry {
        let src = r#"(model: "cube", textures: {"all": "t"}, solid: true, layer: Opaque)"#;
        let blocks: BTreeMap<String, BlockFile> = ["dirt", "stone"]
            .iter()
            .map(|n| ((*n).to_owned(), BlockFile::from_ron(src).unwrap()))
            .collect();
        let cube =
            r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {}))"#;
        let models = HashMap::from([(
            "cube".to_owned(),
            ModelFile::from_ron(cube).unwrap(),
        )]);
        let textures = TextureTable(HashMap::from([(
            "t".to_owned(),
            TextureRef::default(),
        )]));
        RegistryBuilder {
            blocks: &blocks,
            models: &models,
            textures: &textures,
        }
        .build()
        .unwrap()
    }

    #[test]
    fn hotbar_resolves_names_in_order() {
        let r = registry();
        let bar =
            Hotbar::resolve(vec!["stone".into(), "dirt".into()], &r).unwrap();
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
        let err =
            Hotbar::resolve(vec!["gold".into()], &registry()).unwrap_err();
        assert!(
            matches!(err, ContentError::UnknownHotbarBlock { ref name } if name == "gold")
        );
    }

    #[test]
    fn hotbar_rejects_more_than_nine_slots() {
        let err =
            Hotbar::resolve(vec!["dirt".into(); 10], &registry()).unwrap_err();
        assert_eq!(err.to_string(), "hotbar: 10 entries, at most 9 allowed");
    }
}
