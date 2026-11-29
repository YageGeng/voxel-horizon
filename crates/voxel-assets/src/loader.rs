//! Raw text assets for JSON content files.

use bevy::asset::io::Reader;
use bevy::asset::{Asset, AssetLoader, LoadContext};
use bevy::reflect::TypePath;

/// A `.json` or `.mcmeta` content file, kept as text.
///
/// Bevy picks loaders by extension only, so every JSON file loads as text
/// and is parsed during assembly, where its path says which format it is
/// and `serde_json` errors keep their line and column.
#[derive(Asset, Clone, Debug, TypePath)]
pub struct TextAsset {
    /// The file's UTF-8 contents.
    pub text: String,
}

/// Failure to read a text asset.
#[derive(Debug, thiserror::Error)]
pub enum TextLoadError {
    /// The file could not be read.
    #[error("read failed: {0}")]
    Io(#[from] std::io::Error),
    /// The file is not UTF-8.
    #[error("not UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
}

/// Loads `.json` and `.mcmeta` content files (and pack notes) as
/// [`TextAsset`]s.
#[derive(Default, TypePath)]
pub struct TextLoader;

impl TextLoader {
    /// Extensions this loader handles. `txt` and `md` are loaded only so a
    /// pack's readme and notes do not fail Bevy's folder load (it rejects
    /// files without a loader); assembly then ignores them by path.
    const EXTENSIONS: &[&str] = &["json", "mcmeta", "txt", "md"];
}

impl AssetLoader for TextLoader {
    type Asset = TextAsset;
    type Settings = ();
    type Error = TextLoadError;

    /// Reads the whole file as UTF-8 text.
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        _load_context: &mut LoadContext<'_>,
    ) -> Result<TextAsset, TextLoadError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(TextAsset {
            text: String::from_utf8(bytes)?,
        })
    }

    /// The extensions in [`TextLoader::EXTENSIONS`].
    fn extensions(&self) -> &[&str] {
        TextLoader::EXTENSIONS
    }
}
