//! Content loading: RON block/model files, textures and worldgen config,
//! assembled into engine resources during [`GameState::Loading`].

mod assemble;
mod content;
mod error;
mod handles;
mod loader;
mod state;
mod texture_array;

use bevy::prelude::*;

use crate::handles::LoadingHandles;

pub use content::{
    BlockTextures, Blocks, ContentFailure, Hotbar, WorldgenSettings,
};
pub use error::ContentError;
pub use loader::{
    AnimAsset, BlockAsset, HotbarAsset, ModelAsset, RonLoadError, RonLoader,
    WorldgenAsset,
};
pub use state::GameState;
pub use texture_array::{TextureArray, TextureArrayBuilder};

/// Registers content asset types and drives `Loading -> InGame`.
pub struct VoxelAssetsPlugin;

impl Plugin for VoxelAssetsPlugin {
    fn build(&self, app: &mut App) {
        app.init_state::<GameState>()
            .init_asset::<BlockAsset>()
            .init_asset::<ModelAsset>()
            .init_asset::<AnimAsset>()
            .init_asset::<WorldgenAsset>()
            .init_asset::<HotbarAsset>()
            .register_asset_loader(RonLoader::<BlockAsset>::new(&["block.ron"]))
            .register_asset_loader(RonLoader::<ModelAsset>::new(&["model.ron"]))
            .register_asset_loader(RonLoader::<AnimAsset>::new(&["anim.ron"]))
            .register_asset_loader(RonLoader::<WorldgenAsset>::new(&[
                "worldgen.ron",
            ]))
            .register_asset_loader(RonLoader::<HotbarAsset>::new(&[
                "hotbar.ron",
            ]))
            .add_systems(OnEnter(GameState::Loading), LoadingHandles::start)
            .add_systems(
                Update,
                LoadingHandles::finish.run_if(in_state(GameState::Loading)),
            );
    }
}
