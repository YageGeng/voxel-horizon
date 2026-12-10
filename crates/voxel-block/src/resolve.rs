//! Flattening model `parent` chains and texture variables.

use std::collections::{BTreeMap, HashMap};

use glam::Vec3;
use typed_builder::TypedBuilder;

use crate::error::CycleChain;
use crate::schema::{DisplayFile, ModelFile, RotationFile};
use crate::{Face, ItemDisplay, Quarter, RegistryError, ResourceLocation};

/// A model with its parent chain applied: concrete elements and textures.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedModel {
    /// Model in the chain that defines the elements; `None` without any.
    pub source: Option<ResourceLocation>,
    /// Boxes of the nearest model in the chain that defines any.
    pub elements: Vec<ResolvedElement>,
}

/// One box of a resolved model, in 0..16 cell units.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct ResolvedElement {
    /// Minimum corner.
    pub from: Vec3,
    /// Maximum corner.
    pub to: Vec3,
    /// Rotation of the box about one axis.
    #[builder(default)]
    pub rotation: Option<RotationFile>,
    /// Drawn faces.
    pub faces: Vec<ResolvedFace>,
}

/// One face of a resolved element.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct ResolvedFace {
    /// Side of the element the face lies on.
    pub side: Face,
    /// Concrete texture id.
    pub texture: ResourceLocation,
    /// Side whose full opaque neighbour hides this face.
    #[builder(default)]
    pub cullface: Option<Face>,
    /// Texture rectangle `[u1, v1, u2, v2]` in 0..16.
    pub uv: [f32; 4],
    /// Clockwise texture rotation independent of the element pose.
    pub rotation: Quarter,
    /// Optional palette slot on the owning block.
    #[builder(default)]
    pub tint: Option<usize>,
    /// Enables directional surface lighting.
    pub shade: bool,
    /// Enables vertex AO on eligible faces.
    pub ambient_occlusion: bool,
}

impl ResolvedFace {
    /// Texture rectangle covering the whole texture.
    const FULL_UV: [f32; 4] = [0.0, 0.0, 16.0, 16.0];

    /// Whether the face shows the whole texture unmirrored, so equal
    /// neighbours can merge into one quad that tiles it.
    #[expect(
        clippy::float_cmp_const,
        reason = "merged quads always sample this exact rectangle"
    )]
    pub(crate) fn covers_texture(&self) -> bool {
        self.uv == ResolvedFace::FULL_UV
    }

    /// MC's default texture rectangle for `side` of the box `from..to`.
    fn auto_uv(side: Face, from: Vec3, to: Vec3) -> [f32; 4] {
        let (f, t) = (from, to);
        match side {
            Face::Down => [f.x, 16.0 - t.z, t.x, 16.0 - f.z],
            Face::Up => [f.x, f.z, t.x, t.z],
            Face::North => [16.0 - t.x, 16.0 - t.y, 16.0 - f.x, 16.0 - f.y],
            Face::South => [f.x, 16.0 - t.y, t.x, 16.0 - f.y],
            Face::West => [f.z, 16.0 - t.y, t.z, 16.0 - f.y],
            Face::East => [16.0 - t.z, 16.0 - t.y, 16.0 - f.z, 16.0 - f.y],
        }
    }
}

/// What an item model is made of.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemShape {
    /// A sprite extruded into a slab one texel thick.
    Sprite(ResourceLocation),
    /// Boxes, baked like a block model's.
    Elements(ResolvedModel),
}

/// Resolves models against a table of model files.
pub struct ModelResolver<'a> {
    /// Every model file by id.
    pub models: &'a HashMap<ResourceLocation, ModelFile>,
}

impl ModelResolver<'_> {
    /// Most models one parent chain may hold.
    pub const MAX_CHAIN: usize = 32;

    /// Path of the builtin parent, in the default namespace, whose models are extruded from
    /// their `layer0` sprite. It ends a parent chain without a model file of its own.
    pub const GENERATED: &str = "builtin/generated";

    /// Whether `parent` names the builtin generated model.
    fn is_generated(parent: &ResourceLocation) -> bool {
        parent.namespace() == ResourceLocation::DEFAULT_NAMESPACE
            && parent.path() == Self::GENERATED
    }

    /// Display poses along `id`'s chain; a model's context replaces its parents' as a whole.
    ///
    /// # Errors
    /// Missing or cyclic parents and chains over [`Self::MAX_CHAIN`].
    pub fn display(
        &self,
        id: &ResourceLocation,
    ) -> Result<ItemDisplay, RegistryError> {
        Ok(Self::merged_display(&self.chain(id)?))
    }

    /// What an item model draws, with its display poses: the elements of the nearest model in
    /// its chain that defines any, otherwise the `layer0` sprite of a chain ending in
    /// [`Self::GENERATED`].
    ///
    /// # Errors
    /// [`RegistryError::NotGenerated`] for a chain with neither, an unbound `layer0`, and the
    /// errors of [`Self::resolve`].
    pub fn item(
        &self,
        id: &ResourceLocation,
    ) -> Result<(ItemShape, ItemDisplay), RegistryError> {
        let chain = self.chain(id)?;
        let display = Self::merged_display(&chain);
        if chain.iter().any(|(_, model)| model.elements.is_some()) {
            return Ok((ItemShape::Elements(self.resolve(id)?), display));
        }
        let generated = chain
            .last()
            .and_then(|(_, root)| root.parent.as_ref())
            .is_some_and(Self::is_generated);
        if !generated {
            return Err(RegistryError::NotGenerated {
                model: id.to_string(),
            });
        }
        let layer = TextureBinding::new(id, &chain).resolve("#layer0")?;
        Ok((ItemShape::Sprite(layer), display))
    }

    /// Folds a leaf-first chain's display files, each child overriding its parents per context.
    fn merged_display(
        chain: &[(&ResourceLocation, &ModelFile)],
    ) -> ItemDisplay {
        chain
            .iter()
            .filter_map(|(_, model)| model.display)
            .fold(DisplayFile::default(), DisplayFile::or)
            .into()
    }

    /// Flattens `id`'s parent chain into elements with concrete textures
    /// and texture rectangles.
    ///
    /// # Errors
    /// Missing or cyclic parents, chains over [`Self::MAX_CHAIN`],
    /// unbound or cyclic texture variables, malformed texture ids.
    pub fn resolve(
        &self,
        id: &ResourceLocation,
    ) -> Result<ResolvedModel, RegistryError> {
        let chain = self.chain(id)?;
        let ambient_occlusion = chain
            .iter()
            .find_map(|(_, m)| m.ambientocclusion)
            .unwrap_or(true);
        let binding = TextureBinding::new(id, &chain);
        let Some((source, elements)) =
            chain.iter().find_map(|(owner, model)| {
                model.elements.as_ref().map(|elements| (*owner, elements))
            })
        else {
            return Ok(ResolvedModel {
                source: None,
                elements: Vec::new(),
            });
        };
        let elements = elements
            .iter()
            .map(|element| {
                let (from, to) =
                    (Vec3::from(element.from), Vec3::from(element.to));
                let faces = element
                    .faces
                    .iter()
                    .map(|(side, face)| {
                        let invalid = |field, value| RegistryError::BadFace {
                            model: source.to_string(),
                            side: *side,
                            field,
                            value,
                        };
                        let rotation = Quarter::try_from(face.rotation)
                            .map_err(|crate::InvalidQuarter(angle)| {
                                invalid("rotation", i32::from(angle))
                            })?;
                        let index = face.tintindex.unwrap_or(-1);
                        if index < -1 {
                            return Err(invalid("tintindex", index));
                        }
                        Ok(ResolvedFace::builder()
                            .rotation(rotation)
                            .tint(usize::try_from(index).ok())
                            .shade(element.shade.unwrap_or(true))
                            .ambient_occlusion(ambient_occlusion)
                            .side(*side)
                            .texture(binding.resolve(&face.texture)?)
                            .cullface(face.cullface)
                            .uv(face.uv.unwrap_or_else(|| {
                                ResolvedFace::auto_uv(*side, from, to)
                            }))
                            .build())
                    })
                    .collect::<Result<Vec<_>, RegistryError>>()?;
                Ok(ResolvedElement::builder()
                    .from(from)
                    .to(to)
                    .rotation(element.rotation.clone())
                    .faces(faces)
                    .build())
            })
            .collect::<Result<Vec<_>, RegistryError>>()?;
        Ok(ResolvedModel {
            source: Some(source.clone()),
            elements,
        })
    }

    /// `id` and its ancestors, leaf first.
    fn chain<'m>(
        &'m self,
        id: &'m ResourceLocation,
    ) -> Result<Vec<(&'m ResourceLocation, &'m ModelFile)>, RegistryError> {
        let mut chain: Vec<(&ResourceLocation, &ModelFile)> = Vec::new();
        let mut current = id;
        loop {
            if let Some(start) =
                chain.iter().position(|(seen, _)| *seen == current)
            {
                // Report the loop itself, not the models leading into it.
                let CycleChain(chain) = chain
                    .iter()
                    .skip(start)
                    .map(|(seen, _)| *seen)
                    .chain([current])
                    .collect();
                return Err(RegistryError::ModelCycle { chain });
            }
            if chain.len() == ModelResolver::MAX_CHAIN {
                return Err(RegistryError::ModelTooDeep {
                    model: id.to_string(),
                });
            }
            let referrer = chain.last().map_or(current, |(child, _)| *child);
            let model = self.models.get(current).ok_or_else(|| {
                RegistryError::MissingModel {
                    referrer: referrer.to_string(),
                    model: current.to_string(),
                }
            })?;
            chain.push((current, model));
            match &model.parent {
                Some(parent) if !Self::is_generated(parent) => current = parent,
                // The builtin generated parent has no file; it only marks extruded sprites.
                _ => return Ok(chain),
            }
        }
    }
}

/// Texture variables bound along one model's parent chain.
struct TextureBinding<'a> {
    /// Model being resolved, for error messages.
    model: &'a ResourceLocation,
    /// Variable to value, children overriding parents.
    textures: BTreeMap<&'a str, &'a str>,
}

impl<'a> TextureBinding<'a> {
    /// Merges the textures of `chain` (leaf first) for `model`.
    fn new(
        model: &'a ResourceLocation,
        chain: &[(&'a ResourceLocation, &'a ModelFile)],
    ) -> Self {
        // Root first, so each child overrides what its parent bound.
        let textures = chain
            .iter()
            .rev()
            .flat_map(|(_, file)| &file.textures)
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        Self { model, textures }
    }

    /// Follows `#variable` references in `value` to a texture id.
    fn resolve(&self, value: &str) -> Result<ResourceLocation, RegistryError> {
        let mut seen: Vec<&str> = Vec::new();
        let mut value = value;
        while let Some(variable) = value.strip_prefix('#') {
            if seen.contains(&variable) {
                return Err(RegistryError::TextureVariableCycle {
                    model: self.model.to_string(),
                    variable: variable.to_owned(),
                });
            }
            seen.push(variable);
            value = self.textures.get(variable).copied().ok_or_else(|| {
                RegistryError::UnresolvedTexture {
                    model: self.model.to_string(),
                    variable: variable.to_owned(),
                }
            })?;
        }
        value.parse().map_err(|source| RegistryError::InvalidId {
            referrer: self.model.to_string(),
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::schema::{FromJson, ModelFile};
    use crate::{Face, RegistryError, ResourceLocation};

    /// Builds a model table from `(id, json)` pairs.
    fn models(list: &[(&str, &str)]) -> HashMap<ResourceLocation, ModelFile> {
        list.iter()
            .map(|(id, src)| {
                (id.parse().unwrap(), ModelFile::from_json(src).unwrap())
            })
            .collect()
    }

    /// Resolves `id` in `table`.
    fn resolve(
        table: &HashMap<ResourceLocation, ModelFile>,
        id: &str,
    ) -> Result<ResolvedModel, RegistryError> {
        ModelResolver { models: table }.resolve(&id.parse().unwrap())
    }

    /// Texture of the face on `side` of the first element.
    fn texture(model: &ResolvedModel, side: Face) -> String {
        model.elements[0]
            .faces
            .iter()
            .find(|f| f.side == side)
            .unwrap()
            .texture
            .to_string()
    }

    const CUBE: &str = r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],
        "faces":{"up":{"texture":"#top","cullface":"up"},
                 "north":{"texture":"#side"}}}]}"##;

    /// Child textures override the parent's; elements come from the parent.
    #[test]
    fn child_overrides_parent_textures() {
        let table = models(&[
            ("block/cube", CUBE),
            (
                "block/cube_all",
                r##"{"parent":"block/cube","textures":{"top":"#all","side":"#all"}}"##,
            ),
            (
                "block/stone",
                r#"{"parent":"block/cube_all","textures":{"all":"block/stone"}}"#,
            ),
            (
                "block/odd",
                r#"{"parent":"block/cube_all",
                    "textures":{"all":"block/stone","side":"block/other"}}"#,
            ),
        ]);
        let stone = resolve(&table, "block/stone").unwrap();
        assert_eq!(texture(&stone, Face::Up), "horizon:block/stone");
        assert_eq!(texture(&stone, Face::North), "horizon:block/stone");
        let up = stone.elements[0].faces.iter().find(|f| f.side == Face::Up);
        assert_eq!(up.unwrap().cullface, Some(Face::Up));
        let odd = resolve(&table, "block/odd").unwrap();
        assert_eq!(texture(&odd, Face::North), "horizon:block/other");
    }

    /// A variable used by a parent's element is bound by a grandchild.
    #[test]
    fn grandchild_binds_parent_variable() {
        let table = models(&[
            ("base", CUBE),
            ("mid", r#"{"parent":"base"}"#),
            (
                "leaf",
                r#"{"parent":"mid","textures":{"top":"t","side":"s"}}"#,
            ),
        ]);
        let leaf = resolve(&table, "leaf").unwrap();
        assert_eq!(texture(&leaf, Face::North), "horizon:s");
    }

    /// Child elements replace the parent's elements entirely.
    #[test]
    fn child_elements_replace_parent_elements() {
        let table = models(&[
            ("base", CUBE),
            (
                "child",
                r#"{"parent":"base","textures":{"top":"t","side":"s"},
                    "elements":[
                      {"from":[0,0,0],"to":[16,8,16],"faces":{"up":{"texture":"t"}}},
                      {"from":[0,8,0],"to":[8,16,16],"faces":{"up":{"texture":"t"}}}]}"#,
            ),
        ]);
        assert_eq!(resolve(&table, "child").unwrap().elements.len(), 2);
    }

    /// Cycles name the whole chain; more than 32 models is an error.
    #[test]
    fn parent_cycle_and_depth_are_errors() {
        let table =
            models(&[("a", r#"{"parent":"b"}"#), ("b", r#"{"parent":"a"}"#)]);
        assert_eq!(
            resolve(&table, "a").unwrap_err(),
            RegistryError::ModelCycle {
                chain: "horizon:a -> horizon:b -> horizon:a".to_owned()
            }
        );
        let chain = |len: usize| {
            let mut list: Vec<(String, String)> = (0..len - 1)
                .map(|i| {
                    (format!("m{i}"), format!(r#"{{"parent":"m{}"}}"#, i + 1))
                })
                .collect();
            list.push((format!("m{}", len - 1), CUBE.to_owned()));
            list
        };
        let table = |list: &[(String, String)]| {
            let pairs: Vec<(&str, &str)> =
                list.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            models(&pairs)
        };
        assert!(
            ModelResolver {
                models: &table(&chain(32))
            }
            .resolve(&"m0".parse().unwrap())
            .is_err_and(|e| matches!(
                e,
                RegistryError::UnresolvedTexture { .. }
            ))
        );
        assert_eq!(
            ModelResolver {
                models: &table(&chain(33))
            }
            .resolve(&"m0".parse().unwrap())
            .unwrap_err(),
            RegistryError::ModelTooDeep {
                model: "horizon:m0".to_owned()
            }
        );
    }

    /// A cycle reached through a leaf reports only the loop.
    #[test]
    fn cycle_chain_starts_at_the_loop() {
        let table = models(&[
            ("x", r#"{"parent":"a"}"#),
            ("a", r#"{"parent":"b"}"#),
            ("b", r#"{"parent":"a"}"#),
        ]);
        assert_eq!(
            resolve(&table, "x").unwrap_err(),
            RegistryError::ModelCycle {
                chain: "horizon:a -> horizon:b -> horizon:a".to_owned()
            }
        );
    }

    /// A missing parent names the child that referenced it.
    #[test]
    fn missing_parent_names_child() {
        let table = models(&[("child", r#"{"parent":"gone"}"#)]);
        assert_eq!(
            resolve(&table, "child").unwrap_err(),
            RegistryError::MissingModel {
                referrer: "horizon:child".to_owned(),
                model: "horizon:gone".to_owned(),
            }
        );
    }

    /// Unbound and cyclic texture variables are errors.
    #[test]
    fn texture_variable_errors() {
        let table = models(&[
            ("base", CUBE),
            (
                "cyclic",
                r##"{"parent":"base","textures":{"top":"#a","a":"#b","b":"#a","side":"s"}}"##,
            ),
            ("unbound", r#"{"parent":"base","textures":{"side":"s"}}"#),
        ]);
        assert_eq!(
            resolve(&table, "cyclic").unwrap_err(),
            RegistryError::TextureVariableCycle {
                model: "horizon:cyclic".to_owned(),
                variable: "a".to_owned(),
            }
        );
        assert_eq!(
            resolve(&table, "unbound").unwrap_err(),
            RegistryError::UnresolvedTexture {
                model: "horizon:unbound".to_owned(),
                variable: "top".to_owned(),
            }
        );
    }

    /// Extruded item models: a handheld chain over the builtin generated parent.
    fn item_models() -> HashMap<ResourceLocation, ModelFile> {
        models(&[
            (
                "item/generated",
                r#"{"parent":"builtin/generated",
                    "display":{"ground":{"scale":[2,2,2]}}}"#,
            ),
            (
                "item/handheld",
                r#"{"parent":"item/generated","display":{"thirdperson_righthand":
                    {"rotation":[0,0,90],"translation":[16,0,0]}}}"#,
            ),
            (
                "item/pick",
                r#"{"parent":"item/handheld","textures":{"layer0":"item/pick"}}"#,
            ),
            (
                "item/knife",
                r#"{"parent":"item/handheld","display":{"firstperson_righthand":
                    {"translation":[0,16,0]}}}"#,
            ),
            ("block/cube", CUBE),
        ])
    }

    /// Each display context is replaced as a whole by the nearest model that sets it.
    #[test]
    fn child_display_overrides_parent_per_context() {
        let table = item_models();
        let resolver = ModelResolver { models: &table };
        let d = resolver.display(&"item/pick".parse().unwrap()).unwrap();
        assert_eq!(d.ground.scale, Vec3::splat(2.));
        assert_eq!(d.third_person.translation, Vec3::X);
        assert!(d.third_person.rotation.abs_diff_eq(
            glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            1e-6
        ));
        assert_eq!(d.gui, crate::DisplayTransform::default());
        // Without a first-person pose the hand holds it as seen from outside.
        assert_eq!(d.first_person, d.third_person);
        let knife = resolver.display(&"item/knife".parse().unwrap()).unwrap();
        assert_eq!(knife.first_person.translation, Vec3::Y);
        assert_eq!(knife.third_person, d.third_person);
    }

    /// The builtin parent ends a chain without a model file and names the sprite layer.
    #[test]
    fn builtin_generated_parent_needs_no_file() {
        let table = item_models();
        let resolver = ModelResolver { models: &table };
        let pick = "item/pick".parse().unwrap();
        assert!(resolver.resolve(&pick).unwrap().elements.is_empty());
        let (shape, display) = resolver.item(&pick).unwrap();
        assert_eq!(
            shape,
            ItemShape::Sprite("horizon:item/pick".parse().unwrap())
        );
        assert_eq!(display, resolver.display(&pick).unwrap());
    }

    /// Elements anywhere in the chain win over an extruded sprite, as in MC; a chain with
    /// neither is not an item model.
    #[test]
    fn item_models_are_elements_or_sprites() {
        let mut table = item_models();
        table.extend(models(&[
            (
                "item/boxed",
                r##"{"parent":"item/pick","elements":[{"from":[0,0,0],"to":[1,1,1],
                    "faces":{"up":{"texture":"#layer0"}}}]}"##,
            ),
            ("item/bare", r#"{"textures":{"layer0":"item/bare"}}"#),
        ]));
        let resolver = ModelResolver { models: &table };
        let (shape, display) =
            resolver.item(&"item/boxed".parse().unwrap()).unwrap();
        let ItemShape::Elements(model) = shape else {
            panic!("expected elements, got {shape:?}");
        };
        assert_eq!(
            model.elements[0].faces[0].texture.to_string(),
            "horizon:item/pick"
        );
        assert_eq!(display.ground.scale, Vec3::splat(2.));
        assert!(matches!(
            resolver.item(&"item/bare".parse().unwrap()),
            Err(RegistryError::NotGenerated { .. })
        ));
    }

    /// Auto-UV follows MC's table for every side of an uneven box.
    #[test]
    fn auto_uv_matches_mc_table() {
        let table = models(&[(
            "box",
            r#"{"elements":[{"from":[2,1,3],"to":[10,8,13],"faces":{
                "down":{"texture":"t"},"up":{"texture":"t"},
                "north":{"texture":"t"},"south":{"texture":"t"},
                "west":{"texture":"t"},"east":{"texture":"t"}}}]}"#,
        )]);
        let model = resolve(&table, "box").unwrap();
        let uv = |side: Face| {
            model.elements[0]
                .faces
                .iter()
                .find(|f| f.side == side)
                .unwrap()
                .uv
        };
        assert_eq!(uv(Face::Down), [2., 3., 10., 13.]);
        assert_eq!(uv(Face::Up), [2., 3., 10., 13.]);
        assert_eq!(uv(Face::North), [6., 8., 14., 15.]);
        assert_eq!(uv(Face::South), [2., 8., 10., 15.]);
        assert_eq!(uv(Face::West), [3., 8., 13., 15.]);
        assert_eq!(uv(Face::East), [3., 8., 13., 15.]);
    }
}
