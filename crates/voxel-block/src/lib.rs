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
mod location;
mod paint;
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
pub use item::{DisplayTransform, ItemDisplay, ItemModel};
pub use location::{LocationError, ResourceLocation};
pub use paint::{FacePaint, Paint, PaintPalette};
pub use registry::{BlockDef, BlockRegistry, EmissionTable};
pub use resolve::{ItemShape, ModelResolver};
pub use schema::{
    AnimationMeta, BadVariant, BiomeTint, BlockDataFile, BlockStateFile,
    CompositeLayer, CompositeTextureFile, DisplayFile, ElementFile,
    EmissionMeta, FaceFile, FluidFile, FromJson, FuelFile, FuelMapFile,
    IngredientFile, ItemDataFile, KnappingFile, Layer, LightEmission, McMeta,
    ModelFile, RecipeFile, RecipeResultFile, RotationFile, SmeltingResultFile,
    TagEntry, TagFile, ToolFile, TransformFile, VariantModel, VariantValue,
    ViewMedium,
};
pub use state::{BakedFace, BlockState, SupportType, TileKey};
pub use tags::{TagExpander, TagId};
pub use texture::{TextureRef, TextureTable};
