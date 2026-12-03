//! Block identities, content file formats and the baked block registry.

mod aabb;
mod bake;
mod behavior;
mod coverage;
mod error;
mod face;
mod hardness;
mod id;
mod location;
mod paint;
mod registry;
mod resolve;
mod schema;
mod state;
mod tags;
mod texture;

pub use aabb::Aabb;
pub use bake::RegistryBuilder;
pub use behavior::{BehaviorFile, CollisionShape};
pub use error::RegistryError;
pub use face::{Axis, Face, InvalidQuarter, Quarter};
pub use hardness::Hardness;
pub use id::BlockId;
pub use location::{LocationError, ResourceLocation};
pub use paint::{FacePaint, Paint, PaintPalette};
pub use registry::{BlockDef, BlockRegistry, EmissionTable};
pub use schema::{
    AnimationMeta, BadVariant, BlockDataFile, BlockStateFile, CompositeLayer,
    CompositeTextureFile, ElementFile, FaceFile, FromJson, Layer, McMeta,
    ModelFile, RotationFile, TagEntry, TagFile, VariantModel, VariantValue,
    ViewMedium,
};
pub use state::{BakedFace, BlockState, TileKey};
pub use tags::TagId;
pub use texture::{TextureRef, TextureTable};
