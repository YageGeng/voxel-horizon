//! Block identities, content file formats and the baked block registry.

mod aabb;
mod bake;
mod behavior;
mod coverage;
mod error;
mod face;
mod fluid;
mod hardness;
mod id;
mod item;
mod paint;
mod placement;
pub mod plant;
mod registry;
mod resolve;
mod schema;
mod state;
mod tags;
mod texture;

pub use aabb::Aabb;
pub use bake::{ItemElementBaker, RegistryBuilder};
pub use behavior::{BehaviorFile, CollisionShape};
pub use error::RegistryError;
pub use face::{Axis, Face, InvalidQuarter, Quarter};
pub use fluid::FluidLevel;
pub use hardness::Hardness;
pub use id::BlockId;
pub use item::{
    DisplayHand, DisplayTransform, DisplayView, ItemDisplay, ItemModel,
};
pub use paint::{FacePaint, Paint, PaintPalette};
pub use placement::SpriteFacing;
pub use registry::{BlockDef, BlockRegistry, EmissionTable};
pub use resolve::{ItemShape, ModelResolver};
pub use schema::{
    AnimationMeta, BadVariant, BiomeTint, BlockDataFile, BlockStateFile,
    CompositeLayer, CompositeTextureFile, DisplayFile, ElementFile,
    EmissionMeta, FaceFile, FluidFile, FromJson, FuelFile, FuelMapFile,
    IngredientFile, ItemDataFile, Layer, LightEmission, McMeta, ModelFile,
    PlantModel, PlantVariants, RecipeFile, RecipeResultFile, RotationFile,
    SmeltingResultFile, StateDrop, TagEntry, TagFile, ToolFile, TransformFile,
    VariantModel, VariantValue, ViewMedium,
};
pub use state::{BakedFace, BlockState, PlantVoxel, SupportType, TileKey};
pub use tags::{TagExpander, TagId};
pub use texture::{TextureRef, TextureTable};
pub use voxel_core::{LocationError, ResourceLocation};
