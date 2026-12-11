//! Content loading: the `content/` pack (MC-style JSON blockstates,
//! models, block data, item data, tags, recipes, textures and worldgen
//! settings), assembled
//! into engine resources during [`GameState::Loading`].

mod assemble;
mod content;
mod error;
mod handles;
mod icons;
mod items;
mod lang;
mod loader;
mod path;
mod recipes;
mod sound;
mod texture_array;

use bevy::prelude::*;
use voxel_state::GameState;

use crate::handles::LoadingHandles;

pub use content::{
    BlockTextures, Blocks, ContentFailure, Hotbar, Items, KnappingRecipes,
    Recipes, WorldgenSettings,
};
pub use error::ContentError;
pub use icons::ItemIcons;
pub use items::{BlockItemPoses, ItemDef, ItemRegistry, Tool};
pub use lang::Translations;
pub use loader::{TextAsset, TextLoadError, TextLoader};
pub use sound::{
    PreparedSound, SoundBank, SoundClip, SoundClipError, SoundVariant,
};
pub use texture_array::{OpaqueTexels, TextureArray, TextureArrayBuilder};

/// Loads content during `Loading` and enters the state chosen by [`voxel_state::AfterLoading`].
/// The game chooses `Title`, while examples and tests default to `InGame`.
pub struct VoxelAssetsPlugin;

impl Plugin for VoxelAssetsPlugin {
    /// Registers content asset types and schedules loading and assembly.
    fn build(&self, app: &mut App) {
        // Content-only apps load the same Ogg assets without opening an audio device.
        if !app.world().contains_resource::<Assets<AudioSource>>() {
            app.init_asset::<AudioSource>()
                .init_asset_loader::<bevy::audio::AudioLoader>();
        }
        app.init_state::<GameState>()
            .init_asset::<TextAsset>()
            .register_asset_loader(TextLoader)
            .add_systems(OnEnter(GameState::Loading), LoadingHandles::start)
            .add_systems(
                Update,
                LoadingHandles::finish.run_if(in_state(GameState::Loading)),
            );
    }
}
