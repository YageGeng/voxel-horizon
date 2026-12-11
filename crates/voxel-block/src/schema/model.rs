//! `assets/<ns>/models/**/*.json`: parents, texture variables and boxes.

use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use serde::Deserialize;
use typed_builder::TypedBuilder;

use crate::{Axis, Face, ResourceLocation};

/// A `models/**/*.json` file.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
pub struct ModelFile {
    /// Model this one inherits textures and elements from.
    #[builder(default)]
    pub parent: Option<ResourceLocation>,
    /// Texture variable to a texture id or another `#variable`.
    #[serde(default)]
    #[builder(default)]
    pub textures: BTreeMap<String, String>,
    /// Boxes; when present they replace the parent's entirely.
    #[builder(default)]
    pub elements: Option<Vec<ElementFile>>,
    /// Optional model-level AO override, inherited from the nearest parent.
    #[builder(default)]
    pub ambientocclusion: Option<bool>,
    /// Item poses per display context; each context overrides the parent's as a whole.
    #[builder(default)]
    pub display: Option<DisplayFile>,
}

/// The `display` contexts this engine draws; other MC contexts such as `fixed` are ignored,
/// and omitted left-hand poses mirror the right.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, TypedBuilder)]
pub struct DisplayFile {
    /// Held in the avatar's right hand, seen from outside.
    #[serde(default)]
    #[builder(default)]
    pub thirdperson_righthand: Option<TransformFile>,
    /// Held in the avatar's left hand, seen from outside.
    #[serde(default)]
    #[builder(default)]
    pub thirdperson_lefthand: Option<TransformFile>,
    /// Held in the first-person arms' right hand.
    #[serde(default)]
    #[builder(default)]
    pub firstperson_righthand: Option<TransformFile>,
    /// Held in the first-person arms' left hand.
    #[serde(default)]
    #[builder(default)]
    pub firstperson_lefthand: Option<TransformFile>,
    /// Lying on the ground as a dropped item.
    #[serde(default)]
    #[builder(default)]
    pub ground: Option<TransformFile>,
    /// Shown as an inventory icon.
    #[serde(default)]
    #[builder(default)]
    pub gui: Option<TransformFile>,
}

/// One display pose in MC units: degrees, 1/16 block and a scale factor.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct TransformFile {
    /// Rotation about X, then Y, then Z, in degrees.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Offset in 1/16 block.
    #[serde(default)]
    pub translation: [f32; 3],
    /// Per-axis scale factor.
    #[serde(default = "TransformFile::unit_scale")]
    pub scale: [f32; 3],
}

impl DisplayFile {
    /// The contexts this file sets, falling back to `parent` for the others.
    #[must_use]
    pub fn or(self, parent: Self) -> Self {
        Self::builder()
            .thirdperson_righthand(
                self.thirdperson_righthand.or(parent.thirdperson_righthand),
            )
            .thirdperson_lefthand(
                self.thirdperson_lefthand.or(parent.thirdperson_lefthand),
            )
            .firstperson_righthand(
                self.firstperson_righthand.or(parent.firstperson_righthand),
            )
            .firstperson_lefthand(
                self.firstperson_lefthand.or(parent.firstperson_lefthand),
            )
            .ground(self.ground.or(parent.ground))
            .gui(self.gui.or(parent.gui))
            .build()
    }
}

impl TransformFile {
    /// Scale of a pose that leaves the model's size unchanged.
    fn unit_scale() -> [f32; 3] {
        [1.; 3]
    }
}

/// One box of a model, in 0..16 cell units.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
pub struct ElementFile {
    /// Minimum corner.
    pub from: [f32; 3],
    /// Maximum corner.
    pub to: [f32; 3],
    /// Rotation of the box about one axis.
    #[builder(default)]
    pub rotation: Option<RotationFile>,
    /// Faces to draw; missing faces are not drawn.
    pub faces: BTreeMap<Face, FaceFile>,
    /// Whether these faces receive directional lighting.
    #[builder(default)]
    pub shade: Option<bool>,
}

/// Rotation of an element.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
pub struct RotationFile {
    /// Pivot, in 0..16 cell units.
    pub origin: [f32; 3],
    /// Rotation axis.
    pub axis: Axis,
    /// Angle in degrees: -45, -22.5, 0, 22.5 or 45.
    pub angle: f32,
    /// Stretch the box so it still spans the block after rotating.
    #[serde(default)]
    #[builder(default)]
    pub rescale: bool,
}

impl RotationFile {
    /// Angles MC accepts, in degrees.
    const ANGLES: [f32; 5] = [-45.0, -22.5, 0.0, 22.5, 45.0];

    /// Whether the angle is one MC accepts.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        RotationFile::ANGLES
            .iter()
            .any(|a| (a - self.angle).abs() < 1e-4)
    }

    /// Whether the rotation turns the element at all.
    #[must_use]
    pub fn turns(&self) -> bool {
        self.angle.abs() > 1e-4
    }

    /// Rotates `p` (cell units, 0..1) about the origin; with `rescale`,
    /// stretches the two other axes by `1/cos(angle)` as MC does, so a
    /// diagonal plane still spans the block.
    #[must_use]
    pub fn apply(&self, p: Vec3) -> Vec3 {
        let origin = Vec3::from(self.origin) / 16.0;
        let axis = self.axis.unit();
        let angle = self.angle.to_radians();
        let mut v = Quat::from_axis_angle(axis, angle) * (p - origin);
        if self.rescale {
            let stretch = 1.0 / angle.cos();
            v *= Vec3::splat(stretch) - axis * (stretch - 1.0);
        }
        v + origin
    }
}

/// One drawn face of an element.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
pub struct FaceFile {
    /// Texture id or `#variable`.
    pub texture: String,
    /// Side whose full opaque neighbour hides this face.
    #[builder(default)]
    pub cullface: Option<Face>,
    /// Texture rectangle `[u1, v1, u2, v2]` in 0..16; derived when absent.
    #[builder(default)]
    pub uv: Option<[f32; 4]>,
    /// Clockwise rotation inside the UV rectangle, in degrees.
    #[serde(default)]
    #[builder(default)]
    pub rotation: u16,
    /// Index in the block tint palette; absent or -1 preserves the texture.
    #[builder(default)]
    pub tintindex: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// MC models ignore fields this engine does not use.
    #[test]
    fn model_ignores_unknown_mc_fields() {
        let m = ModelFile::from_json(
            r#"{"parent":"block/cube","display":{},"gui_light":"side",
                "textures":{"all":"block/stone"}}"#,
        )
        .unwrap();
        assert_eq!(m.parent.unwrap().to_string(), "horizon:block/cube");
        assert_eq!(m.textures["all"], "block/stone");
        assert!(m.elements.is_none());
    }

    /// Elements, faces, uv and rotation read with MC names.
    #[test]
    fn element_with_rotation_parses() {
        let m = ModelFile::from_json(
            r##"{"elements":[{"from":[0.8,0,8],"to":[15.2,16,8],
              "rotation":{"origin":[8,8,8],"axis":"y","angle":45,"rescale":true},
              "faces":{"north":{"texture":"#cross","uv":[0,0,16,16],
                                "cullface":"down"}}}]}"##,
        )
        .unwrap();
        let e = &m.elements.unwrap()[0];
        let rotation = e.rotation.as_ref().unwrap();
        assert!(rotation.rescale);
        assert_eq!(rotation.axis, crate::Axis::Y);
        assert_eq!(e.faces[&Face::North].uv, Some([0., 0., 16., 16.]));
        assert_eq!(e.faces[&Face::North].cullface, Some(Face::Down));
    }
}
