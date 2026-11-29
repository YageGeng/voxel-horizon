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
    /// Block content is inconsistent.
    #[error(transparent)]
    Registry(#[from] RegistryError),
    /// Worldgen names an unknown block.
    #[error(transparent)]
    Worldgen(#[from] WorldgenError),
    /// The hotbar names an unknown block.
    #[error("hotbar: unknown block `{name}`")]
    UnknownHotbarBlock {
        /// Unknown block name.
        name: String,
    },
    /// The hotbar lists more blocks than it has slots.
    #[error("hotbar: {len} entries, at most 9 allowed")]
    HotbarTooLong {
        /// Number of entries in `hotbar.ron`.
        len: usize,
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
