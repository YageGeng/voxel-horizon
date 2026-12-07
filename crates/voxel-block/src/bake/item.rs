//! Bakes the elements of an item model, such as a tool built from boxes.

use crate::bake::{ElementShape, FaceOwner, Pose};
use crate::resolve::{ResolvedFace, ResolvedModel};
use crate::schema::RotationFile;
use crate::{
    FacePaint, ItemDisplay, ItemModel, Layer, RegistryError, ResourceLocation,
    TextureTable,
};

/// Bakes one item model's elements against the packed texture table. Items never sit in the
/// world grid, so their faces hide nothing, draw with the default white, shaded paint, and
/// their elements may turn by any angle.
pub struct ItemElementBaker<'a> {
    /// Item model id, named in errors.
    pub model: &'a ResourceLocation,
    /// Texture array locations by texture id.
    pub textures: &'a TextureTable,
}

impl ItemElementBaker<'_> {
    /// Bakes `resolved` into cutout geometry posed by `display`.
    ///
    /// # Errors
    /// Invalid element rotations, textures missing from the table, UVs out of range, and
    /// faces asking for a tint or for no shading, which items do not support.
    pub fn bake(
        &mut self,
        resolved: &ResolvedModel,
        display: ItemDisplay,
    ) -> Result<ItemModel, RegistryError> {
        let owner = resolved.source.as_ref().unwrap_or(self.model);
        let mut faces = Vec::new();
        for element in &resolved.elements {
            let shape =
                ElementShape::new(element, Pose::default(), owner, self)?;
            for face in &element.faces {
                faces.push(shape.bake_face(face, self)?.0);
            }
        }
        Ok(ItemModel::builder()
            .faces(faces)
            .layer(Layer::Cutout)
            .display(display)
            .build())
    }
}

impl FaceOwner for ItemElementBaker<'_> {
    fn name(&self) -> &ResourceLocation {
        self.model
    }

    fn textures(&self) -> &TextureTable {
        self.textures
    }

    fn paint(
        &mut self,
        face: &ResolvedFace,
    ) -> Result<FacePaint, RegistryError> {
        if face.tint.is_some() || !face.shade {
            return Err(RegistryError::ItemFacePaint {
                model: self.model.to_string(),
                side: face.side,
            });
        }
        Ok(FacePaint::default())
    }

    fn hides_neighbours(&self) -> bool {
        false
    }

    /// Items never join the world grid, so a turn of any finite angle is fine: curved tool
    /// heads need finer steps than MC's 22.5 degrees. Rescaling divides by the angle's cosine,
    /// so it stays within MC's ±45 degrees, where the stretch is finite and positive.
    fn accepts(&self, rotation: &RotationFile) -> bool {
        rotation.angle.is_finite()
            && (!rotation.rescale || rotation.angle.abs() <= 45.0)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use glam::Vec3;

    use super::*;
    use crate::schema::{FromJson, ModelFile};
    use crate::{ItemShape, ModelResolver, TextureRef};

    /// Resolves `json` as `item/tool` and bakes it against a table holding `item/wood` at
    /// layer 3.
    fn bake(json: &str) -> Result<ItemModel, RegistryError> {
        let id: ResourceLocation = "item/tool".parse().unwrap();
        let models =
            HashMap::from([(id.clone(), ModelFile::from_json(json).unwrap())]);
        let (shape, display) = ModelResolver { models: &models }.item(&id)?;
        let resolved = match shape {
            ItemShape::Elements(resolved) => resolved,
            ItemShape::Sprite(_) => ResolvedModel {
                source: None,
                elements: Vec::new(),
            },
        };
        let textures = TextureTable(HashMap::from([(
            "item/wood".parse().unwrap(),
            TextureRef { base_layer: 3 },
        )]));
        ItemElementBaker {
            model: &id,
            textures: &textures,
        }
        .bake(&resolved, display)
    }

    /// Every authored face becomes one cutout quad in cell units, with the default paint
    /// and its texture's layer; a box turned by an angle blocks reject keeps its turned normal.
    #[test]
    fn elements_bake_to_default_painted_quads() {
        let model = bake(
            r##"{"textures":{"wood":"item/wood"},"elements":[
                {"from":[7,0,7],"to":[9,16,9],"faces":{"north":{"texture":"#wood"},
                    "south":{"texture":"#wood"},"up":{"texture":"#wood"}}},
                {"from":[4,12,7.5],"to":[12,14,8.5],
                    "rotation":{"origin":[8,13,8],"axis":"z","angle":10},
                    "faces":{"south":{"texture":"#wood"}}}]}"##,
        )
        .unwrap();
        assert_eq!(model.faces.len(), 4);
        assert_eq!(model.layer, Layer::Cutout);
        assert_eq!(model.sprite, None);
        assert!(model.faces.iter().all(|f| f.paint == FacePaint::default()
            && f.texture == TextureRef { base_layer: 3 }));
        let up = model.faces.iter().find(|f| f.normal == Vec3::Y).unwrap();
        assert!(up.corners.iter().all(|c| (c.y - 1.0).abs() < 1e-6));
        // The turned box still faces +Z: its rotation is about that axis.
        assert!(
            model.faces[3].normal.abs_diff_eq(Vec3::Z, 1e-6),
            "{:?}",
            model.faces[3].normal
        );
    }

    /// Tints and unshaded faces belong to blocks; an item model asking for them fails.
    #[test]
    fn tinted_or_unshaded_faces_are_rejected() {
        for json in [
            r##"{"elements":[{"from":[0,0,0],"to":[1,1,1],
                "faces":{"up":{"texture":"item/wood","tintindex":0}}}]}"##,
            r##"{"elements":[{"from":[0,0,0],"to":[1,1,1],"shade":false,
                "faces":{"up":{"texture":"item/wood"}}}]}"##,
        ] {
            assert!(matches!(
                bake(json),
                Err(RegistryError::ItemFacePaint {
                    side: crate::Face::Up,
                    ..
                })
            ));
        }
    }

    /// Rescaling divides by the angle's cosine, so it is refused beyond 45 degrees, while an
    /// unscaled turn of 135 degrees is fine.
    #[test]
    fn rescale_stays_within_forty_five_degrees() {
        let turned = |angle: f32, rescale: bool| {
            bake(&format!(
                r##"{{"elements":[{{"from":[0,0,0],"to":[1,1,1],
                    "rotation":{{"origin":[0,0,0],"axis":"z","angle":{angle},"rescale":{rescale}}},
                    "faces":{{"up":{{"texture":"item/wood"}}}}}}]}}"##
            ))
        };
        turned(135.0, false).unwrap();
        turned(30.0, true).unwrap();
        assert!(matches!(
            turned(90.0, true),
            Err(RegistryError::BadElementRotation { .. })
        ));
    }
}
