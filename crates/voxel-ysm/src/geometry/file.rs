//! The Bedrock geometry JSON (format 1.12.0) as authored.

use std::collections::HashMap;

use glam::Vec2;
use serde::Deserialize;

use super::GeometryError;

/// A geometry file.
#[derive(Debug, Deserialize)]
pub(super) struct GeometryFile {
    /// The models it defines; YSM reads the first.
    #[serde(rename = "minecraft:geometry")]
    pub geometry: Vec<ModelFile>,
}

/// One model.
#[derive(Debug, Deserialize)]
pub(super) struct ModelFile {
    /// Texture size and other metadata.
    #[serde(default)]
    pub description: DescriptionFile,
    /// The bones, in any order.
    #[serde(default)]
    pub bones: Vec<BoneFile>,
}

/// A model's metadata.
#[derive(Debug, Default, Deserialize)]
pub(super) struct DescriptionFile {
    /// Texture width in texels; 0 means 64.
    #[serde(default)]
    pub texture_width: f32,
    /// Texture height in texels; 0 means 64.
    #[serde(default)]
    pub texture_height: f32,
}

impl DescriptionFile {
    /// The texture size in texels; unset dimensions are 64.
    pub fn texture_size(&self) -> Vec2 {
        Vec2::new(self.texture_width, self.texture_height)
            .map(|size| if size > 0. { size } else { 64. })
    }
}

/// One bone.
#[derive(Debug, Deserialize)]
pub(super) struct BoneFile {
    /// Its name, which animations address.
    pub name: String,
    /// Its parent's name.
    #[serde(default)]
    pub parent: Option<String>,
    /// The pivot in pixels.
    #[serde(default)]
    pub pivot: [f32; 3],
    /// The rest rotation in degrees.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Whether its cubes lay out their box UV mirrored.
    #[serde(default)]
    pub mirror: bool,
    /// How far its cubes grow on every side, in pixels.
    #[serde(default)]
    pub inflate: f32,
    /// Its cubes.
    #[serde(default)]
    pub cubes: Vec<CubeFile>,
}

/// One cube; absent fields take Bedrock's defaults.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub(super) struct CubeFile {
    /// The minimum corner in pixels.
    pub origin: [f32; 3],
    /// The size in pixels.
    pub size: [f32; 3],
    /// Box or per-face UV.
    pub uv: Option<UvFile>,
    /// Growth on every side in pixels, overriding the bone's.
    pub inflate: Option<f32>,
    /// The point the cube turns about, in pixels.
    pub pivot: [f32; 3],
    /// The cube's own rotation in degrees.
    pub rotation: [f32; 3],
    /// Mirrored layout and mirrored texture.
    pub mirror: bool,
}

impl Default for CubeFile {
    /// A one-pixel cube at the origin without UV.
    fn default() -> Self {
        Self {
            origin: [0.; 3],
            size: [1.; 3],
            uv: None,
            inflate: None,
            pivot: [0.; 3],
            rotation: [0.; 3],
            mirror: false,
        }
    }
}

/// A cube's texture mapping.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum UvFile {
    /// Box UV: the layout's top-left corner in texels.
    Box([f32; 2]),
    /// One rectangle per face.
    Faces(FacesFile),
}

/// Per-face rectangles; a missing face is not drawn.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FacesFile {
    pub north: Option<FaceFile>,
    pub south: Option<FaceFile>,
    pub east: Option<FaceFile>,
    pub west: Option<FaceFile>,
    pub up: Option<FaceFile>,
    pub down: Option<FaceFile>,
}

/// One face's rectangle in texels; sizes may be negative to flip it.
#[derive(Debug, Deserialize)]
pub(super) struct FaceFile {
    /// The corner.
    pub uv: [f32; 2],
    /// The extent.
    pub uv_size: [f32; 2],
}

impl ModelFile {
    /// File indices of the bones in depth-first order from the roots, each list in file
    /// order, with the file index of each bone's parent.
    pub fn parents_first(
        &self,
    ) -> Result<Vec<(usize, Option<usize>)>, GeometryError> {
        let bones = &self.bones;
        let by_name: HashMap<&str, usize> = bones
            .iter()
            .enumerate()
            .map(|(i, bone)| (bone.name.as_str(), i))
            .collect();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); bones.len()];
        let mut roots = Vec::new();
        for (i, bone) in bones.iter().enumerate() {
            match &bone.parent {
                None => roots.push(i),
                Some(parent) => {
                    let &p = by_name.get(parent.as_str()).ok_or_else(|| {
                        GeometryError::MissingParent {
                            bone: bone.name.clone(),
                            parent: parent.clone(),
                        }
                    })?;
                    if let Some(list) = children.get_mut(p) {
                        list.push(i);
                    }
                },
            }
        }
        let mut order = Vec::with_capacity(bones.len());
        let mut seen = vec![false; bones.len()];
        // Reversed so the stack pops siblings in file order.
        let mut stack: Vec<(usize, Option<usize>)> =
            roots.into_iter().rev().map(|i| (i, None)).collect();
        while let Some((i, parent)) = stack.pop() {
            order.push((i, parent));
            if let Some(flag) = seen.get_mut(i) {
                *flag = true;
            }
            if let Some(list) = children.get(i) {
                stack.extend(list.iter().rev().map(|&child| (child, Some(i))));
            }
        }
        // Bones on a cycle hang from no root and are never reached.
        if let Some((bone, _)) =
            bones.iter().zip(&seen).find(|(_, seen)| !**seen)
        {
            return Err(GeometryError::Cycle {
                bone: bone.name.clone(),
            });
        }
        Ok(order)
    }
}
