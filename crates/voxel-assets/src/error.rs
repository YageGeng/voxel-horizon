//! Content assembly errors.

use bevy::math::UVec2;
use voxel_block::RegistryError;
use voxel_worldgen::WorldgenError;

/// Why content could not be assembled; fatal at startup.
#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    /// A texture does not match the size of the first texture.
    #[error("texture `{texture}`: size {actual} does not match {expected}")]
    TextureSize {
        /// Texture name.
        texture: String,
        /// Size every frame must have.
        expected: UVec2,
        /// Size found.
        actual: UVec2,
    },
    /// An animation strip is not a whole number of square frames.
    #[error("texture `{texture}`: animation strip is not N square frames")]
    BadAnimStrip {
        /// Texture name.
        texture: String,
    },
    /// A texture could not be converted to RGBA8.
    #[error("texture `{texture}`: unsupported pixel format")]
    TextureFormat {
        /// Texture name.
        texture: String,
    },
    /// A composite texture names a missing source or draws outside a source or its canvas.
    #[error("composite texture `{texture}`: {reason}")]
    Composite {
        /// Composite texture name.
        texture: String,
        /// What is wrong with the offending layer.
        reason: String,
    },
    /// Block content is inconsistent.
    #[error(transparent)]
    Registry(#[from] RegistryError),
    /// Worldgen names an unknown block.
    #[error(transparent)]
    Worldgen(#[from] WorldgenError),
    /// The hotbar names an unknown block.
    #[error("hotbar: unknown block `{name}`")]
    UnknownHotbarBlock {
        /// Unknown block id.
        name: voxel_block::ResourceLocation,
    },
    /// The hotbar lists more blocks than it has slots.
    #[error("hotbar: {len} entries, at most 9 allowed")]
    HotbarTooLong {
        /// Number of entries in `hotbar.json`.
        len: usize,
    },
    /// The texture array needs more layers than the GPU allows.
    #[error(
        "texture array needs {layers} layers but at most {limit} are supported; largest animations: {largest}"
    )]
    TooManyLayers {
        /// Layers needed, animation frames included.
        layers: u32,
        /// The device's `max_texture_array_layers`, capped at the packed vertex's 4096 layers.
        limit: u32,
        /// Up to three animated textures with the most frames.
        largest: String,
    },
    /// An item definition or its model is invalid.
    #[error("item `{item}`: {reason}")]
    Item {
        /// Item id.
        item: voxel_block::ResourceLocation,
        /// What is wrong with it.
        reason: String,
    },
    /// Item tags are inconsistent.
    #[error("item tags: {0}")]
    ItemTags(#[source] RegistryError),
    /// A recipe is invalid or names an unknown item or item tag.
    #[error("recipe `{recipe}`: {reason}")]
    Recipe {
        /// Recipe id.
        recipe: voxel_block::ResourceLocation,
        /// What is wrong with it.
        reason: String,
    },
    /// A furnace fuel map names an unknown item or item tag.
    #[error("furnace fuels `{map}`: {reason}")]
    Fuels {
        /// Fuel map id.
        map: voxel_block::ResourceLocation,
        /// What is wrong with it.
        reason: String,
    },
    /// An asset failed to load.
    #[error("failed to load `{path}`: {reason}")]
    Load {
        /// Asset path.
        path: String,
        /// Loader error text.
        reason: String,
    },
}

impl ContentError {
    /// An invalid item definition or item model, naming the item.
    pub(crate) fn item(
        item: &voxel_block::ResourceLocation,
        reason: impl std::fmt::Display,
    ) -> Self {
        Self::Item {
            item: item.clone(),
            reason: reason.to_string(),
        }
    }

    /// An invalid recipe, naming the recipe.
    pub(crate) fn recipe(
        recipe: &voxel_block::ResourceLocation,
        reason: impl std::fmt::Display,
    ) -> Self {
        Self::Recipe {
            recipe: recipe.clone(),
            reason: reason.to_string(),
        }
    }
}
