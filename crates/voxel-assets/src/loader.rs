//! RON asset types and their generic loader.

use std::marker::PhantomData;

use bevy::asset::io::Reader;
use bevy::asset::{Asset, AssetLoader, LoadContext};
use bevy::reflect::TypePath;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use voxel_block::{AnimFile, BlockFile, FromRon, ModelFile};
use voxel_worldgen::WorldgenConfig;

/// A `*.block.ron` file.
#[derive(Asset, Clone, Debug, Deserialize, TypePath)]
#[serde(transparent)]
pub struct BlockAsset(pub BlockFile);

/// A `*.model.ron` file.
#[derive(Asset, Clone, Debug, Deserialize, TypePath)]
#[serde(transparent)]
pub struct ModelAsset(pub ModelFile);

/// A `*.anim.ron` file next to an animated texture.
#[derive(Asset, Clone, Copy, Debug, Deserialize, TypePath)]
#[serde(transparent)]
pub struct AnimAsset(pub AnimFile);

/// The `worldgen.ron` file.
#[derive(Asset, Clone, Debug, Deserialize, TypePath)]
#[serde(transparent)]
pub struct WorldgenAsset(pub WorldgenConfig);

/// The `hotbar.ron` file: block names in slot order.
#[derive(Asset, Clone, Debug, Deserialize, TypePath)]
#[serde(transparent)]
pub struct HotbarAsset(pub Vec<String>);

/// Failure to read or parse a RON asset.
#[derive(Debug, thiserror::Error)]
pub enum RonLoadError {
    /// The file could not be read.
    #[error("read failed: {0}")]
    Io(#[from] std::io::Error),
    /// The file is not UTF-8.
    #[error("not UTF-8: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    /// The RON is malformed; includes line and column.
    #[error("{0}")]
    Parse(#[from] ron::error::SpannedError),
}

/// Loads any RON asset type `A` with the shared content RON options.
#[derive(TypePath)]
pub struct RonLoader<A> {
    extensions: &'static [&'static str],
    marker: PhantomData<fn() -> A>,
}

impl<A> RonLoader<A> {
    /// A loader for files ending in one of `extensions`.
    #[must_use]
    pub const fn new(extensions: &'static [&'static str]) -> Self {
        Self {
            extensions,
            marker: PhantomData,
        }
    }
}

impl<A: Asset + DeserializeOwned> AssetLoader for RonLoader<A> {
    type Asset = A;
    type Settings = ();
    type Error = RonLoadError;

    /// Reads the whole file and parses it with [`FromRon`].
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        _load_context: &mut LoadContext<'_>,
    ) -> Result<A, RonLoadError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(A::from_ron(std::str::from_utf8(&bytes)?)?)
    }

    fn extensions(&self) -> &[&str] {
        self.extensions
    }
}
