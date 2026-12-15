//! JSON schemas for block and item content, recipes, composite textures and texture
//! animation metadata.
//!
//! MC formats (block states, models, tags, recipes, mcmeta) ignore fields this
//! engine does not read, as MC does; this engine's own block data format
//! rejects unknown fields to catch typos.

mod block_data;
mod blockstate;
mod composite;
mod item_data;
mod mcmeta;
mod model;
mod recipe;
mod tag;

use serde::de::DeserializeOwned;

pub use block_data::{
    BiomeTint, BlockDataFile, FluidFile, Layer, LightEmission, StateDrop,
    ViewMedium,
};
pub use blockstate::{
    BadVariant, BlockStateFile, PlantModel, PlantVariants, VariantModel,
    VariantValue,
};
pub use composite::{CompositeLayer, CompositeTextureFile};
pub use item_data::{ItemDataFile, ToolFile};
pub use mcmeta::{AnimationMeta, EmissionMeta, McMeta};
pub use model::{
    DisplayFile, ElementFile, FaceFile, ModelFile, RotationFile, TransformFile,
};
pub use recipe::{
    FuelFile, FuelMapFile, IngredientFile, RecipeFile, RecipeResultFile,
    SmeltingResultFile,
};
pub use tag::{TagEntry, TagFile};

/// Parsing for every JSON content format.
///
/// Implemented for every deserializable type, so any format reads as
/// `ModelFile::from_json(src)`.
pub trait FromJson: DeserializeOwned {
    /// Parses `src`.
    ///
    /// # Errors
    /// Returns the JSON error with its line and column.
    fn from_json(src: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(src)
    }
}

impl<T: DeserializeOwned> FromJson for T {}
