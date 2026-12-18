//! Content loading: the `content/` pack (MC-style JSON blockstates,
//! models, block data, item data, tags, recipes, textures and worldgen
//! settings), assembled
//! into engine resources during [`voxel_core::GameState::Loading`].

mod assemble;
mod content;
mod error;
#[cfg(feature = "client")]
mod handles;
#[cfg(feature = "client")]
mod icons;
mod items;
mod lang;
#[cfg(feature = "client")]
mod loader;
mod opaque;
mod path;
mod recipes;
#[cfg(feature = "client")]
mod sound;
#[cfg(feature = "client")]
mod texture_array;

#[cfg(feature = "client")]
use bevy::prelude::*;
#[cfg(feature = "client")]
use voxel_core::GameState;

#[cfg(feature = "client")]
use crate::handles::LoadingHandles;

#[cfg(feature = "client")]
pub use content::BlockTextures;
pub use content::{
    Blocks, ContentFailure, ContentRules, GameplayHash, Hotbar, Items, Recipes,
    WorldgenSettings,
};
pub use error::ContentError;
#[cfg(feature = "client")]
pub use icons::{IconTint, ItemIcons};
pub use items::{
    BlockItem, BlockItemPoses, ItemDef, ItemModelId, ItemRegistry, Tool,
};
// Diets are gameplay data, available without client features.
pub use lang::Translations;
#[cfg(feature = "client")]
pub use loader::{TextAsset, TextLoadError, TextLoader};
pub use opaque::OpaqueTexels;
pub use recipes::AnimalFoods;
#[cfg(feature = "client")]
pub use sound::{
    PreparedSound, SoundBank, SoundClip, SoundClipError, SoundVariant,
};
#[cfg(feature = "client")]
pub use texture_array::{TextureArray, TextureArrayBuilder, TexturePages};

/// Loads content during `Loading` and enters the state chosen by [`voxel_core::AfterLoading`].
/// The game chooses `Title`, while examples and tests default to `InGame`.
#[cfg(feature = "client")]
pub struct VoxelAssetsPlugin;

#[cfg(feature = "client")]
impl Plugin for VoxelAssetsPlugin {
    /// Registers content asset types and schedules loading and assembly.
    fn build(&self, app: &mut App) {
        // Content-only apps load the same Ogg assets without opening an audio device.
        if !app.world().contains_resource::<Assets<AudioSource>>() {
            app.init_asset::<AudioSource>()
                .init_asset_loader::<bevy::audio::AudioLoader>();
        }
        // A server embedding the content plugin can already own the lifecycle state.
        if !app.world().contains_resource::<State<GameState>>() {
            app.init_state::<GameState>();
        }
        app.init_asset::<TextAsset>()
            .register_asset_loader(TextLoader)
            .add_systems(OnEnter(GameState::Loading), LoadingHandles::start)
            .add_systems(
                Update,
                LoadingHandles::finish.run_if(in_state(GameState::Loading)),
            );
    }
}
