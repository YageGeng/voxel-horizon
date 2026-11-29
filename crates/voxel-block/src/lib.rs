//! Block identities, content file formats and the baked block registry.

mod aabb;
mod bake;
mod error;
mod face;
mod file;
mod id;
mod location;
mod registry;
mod resolve;
mod state;
mod tags;
mod texture;

pub use aabb::Aabb;
pub use bake::RegistryBuilder;
pub use error::RegistryError;
pub use face::{Axis, Face, InvalidQuarter, Quarter};
pub use file::{
    AnimationMeta, BadVariant, BlockDataFile, BlockStateFile, ElementFile,
    FaceFile, FromJson, Layer, McMeta, ModelFile, RotationFile, TagEntry,
    TagFile, VariantModel, VariantValue,
};
pub use id::BlockId;
pub use location::{LocationError, ResourceLocation};
pub use registry::{BlockDef, BlockRegistry};
pub use state::{BakedFace, BlockState, TileKey};
pub use tags::TagId;
pub use texture::{TextureRef, TextureTable};
