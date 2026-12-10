//! Bedrock geometry (format 1.12.0) as YSM reads it: bones in blocks with X negated and
//! rotations in YSM's frame, and every cube baked into one skinned mesh.

mod file;
mod mesh;

use glam::{Mat4, UVec2, Vec3};
use typed_builder::TypedBuilder;

use crate::frame::YsmFrame;
use file::GeometryFile;
use mesh::CubeBaker;
pub use mesh::MeshData;

/// One bone in YSM's frame.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct Bone {
    /// The name animations address it by.
    pub name: String,
    /// The parent's index; parents come before children.
    #[builder(default)]
    pub parent: Option<u16>,
    /// The pivot in model space, in blocks with X negated.
    pub pivot: Vec3,
    /// The rest rotation in radians, Bedrock's X and Y negated, applied X then Y then Z.
    pub rotation: Vec3,
}

/// Every bone of a model, parents first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
    /// The bones; a bone's index is its joint number.
    pub bones: Vec<Bone>,
}

impl Skeleton {
    /// The bone called `name`, ignoring case.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<u16> {
        self.bones
            .iter()
            .position(|bone| bone.name.eq_ignore_ascii_case(name))
            .and_then(|i| u16::try_from(i).ok())
    }

    /// The bones the view turns: those named `Head` once trailing digits are dropped
    /// (`Head`, `Head2`), any case.
    #[must_use]
    pub fn head_group(&self) -> Vec<u16> {
        (0u16..)
            .zip(&self.bones)
            .filter(|(_, bone)| {
                bone.name
                    .trim_end_matches(|c: char| c.is_ascii_digit())
                    .eq_ignore_ascii_case("head")
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Each bone's inverse bind matrix. Mesh vertices stay where the file put them, so a
    /// bone's frame is its pivot: skinning moves a vertex by `T(-pivot)` into it.
    #[must_use]
    pub fn inverse_binds(&self) -> Vec<Mat4> {
        self.bones
            .iter()
            .map(|bone| Mat4::from_translation(-bone.pivot))
            .collect()
    }
}

/// A model: its skeleton, its mesh and the texture size its UVs were authored for.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    /// The bones.
    pub skeleton: Skeleton,
    /// Every cube, skinned to its bone.
    pub mesh: MeshData,
    /// The texture size in texels.
    pub texture_size: UVec2,
}

/// Geometry that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum GeometryError {
    /// Not geometry JSON.
    #[error("invalid geometry JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The file defines no model.
    #[error("the file defines no geometry")]
    Empty,
    /// More bones than joint indices.
    #[error("{0} bones is more than a skin can hold")]
    TooManyBones(usize),
    /// A bone's parent is not defined.
    #[error("bone `{bone}` names missing parent `{parent}`")]
    MissingParent {
        /// The child.
        bone: String,
        /// The parent it names.
        parent: String,
    },
    /// A bone is its own ancestor.
    #[error("bone `{bone}` is its own ancestor")]
    Cycle {
        /// A bone on the cycle.
        bone: String,
    },
}

impl Geometry {
    /// Reads the first model of a geometry file.
    pub fn parse(bytes: &[u8]) -> Result<Self, GeometryError> {
        let file: GeometryFile = serde_json::from_slice(bytes)?;
        let model = file
            .geometry
            .into_iter()
            .next()
            .ok_or(GeometryError::Empty)?;
        let order = model.parents_first()?;
        let texture = model.description.texture_size();
        // File index → joint number.
        let mut joint_of = vec![0u16; model.bones.len()];
        for (joint, &(index, _)) in order.iter().enumerate() {
            if let Some(slot) = joint_of.get_mut(index) {
                *slot = u16::try_from(joint).map_err(|_overflow| {
                    GeometryError::TooManyBones(order.len())
                })?;
            }
        }
        let mut mesh = MeshData::default();
        let mut bones = Vec::with_capacity(order.len());
        for (&(index, parent), joint) in order.iter().zip(0u16..) {
            let Some(bone) = model.bones.get(index) else {
                continue;
            };
            let parent = parent.and_then(|i| joint_of.get(i).copied());
            bones.push(
                Bone::builder()
                    .name(bone.name.clone())
                    .parent(parent)
                    .pivot(Vec3::from(bone.pivot).bedrock_point())
                    .rotation(Vec3::from(bone.rotation).bedrock_rotation())
                    .build(),
            );
            let mut baker = CubeBaker {
                mesh: &mut mesh,
                texture,
            };
            for cube in &bone.cubes {
                baker.cube(cube, joint, bone.inflate, bone.mirror);
            }
        }
        Ok(Self {
            skeleton: Skeleton { bones },
            mesh,
            texture_size: texture.as_uvec2(),
        })
    }
}
