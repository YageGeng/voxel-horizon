//! Bakes block data, blockstate, model and texture files into a
//! [`BlockRegistry`].

use std::collections::{BTreeMap, HashMap};

use glam::{Vec2, Vec3};
use typed_builder::TypedBuilder;

use crate::file::{
    BlockDataFile, BlockStateFile, ModelFile, RotationFile, TagFile,
    VariantValue,
};
use crate::resolve::{ModelResolver, ResolvedElement, ResolvedFace};
use crate::tags::TagExpander;
use crate::{
    Aabb, Axis, BakedFace, BlockDef, BlockId, BlockRegistry, BlockState, Face,
    InvalidQuarter, Layer, Quarter, RegistryError, ResourceLocation,
    TextureRef, TextureTable, TileKey,
};

/// Inputs of a registry build: every loaded content file by id.
#[derive(TypedBuilder)]
pub struct RegistryBuilder<'a> {
    /// Blockstate files; every block needs one.
    pub states: &'a BTreeMap<ResourceLocation, BlockStateFile>,
    /// Block data files; their ids define the block set and, in order,
    /// the state ids.
    pub data: &'a BTreeMap<ResourceLocation, BlockDataFile>,
    /// Model files.
    pub models: &'a HashMap<ResourceLocation, ModelFile>,
    /// Texture array locations by texture id.
    pub textures: &'a TextureTable,
    /// Block tag files.
    pub tags: &'a BTreeMap<ResourceLocation, TagFile>,
}

impl RegistryBuilder<'_> {
    /// Converts a count into a `u16`, reporting overflow as too many
    /// states.
    fn fit_u16(count: usize) -> Result<u16, RegistryError> {
        u16::try_from(count).or(Err(RegistryError::TooManyStates { count }))
    }

    /// Validates all content and bakes every block state.
    ///
    /// # Errors
    /// Returns the first [`RegistryError`] found, naming the block, model
    /// or texture id.
    pub fn build(self) -> Result<BlockRegistry, RegistryError> {
        if let Some(orphan) =
            self.states.keys().find(|id| !self.data.contains_key(*id))
        {
            return Err(RegistryError::MissingBlockData {
                block: orphan.to_string(),
            });
        }
        let air =
            ResourceLocation::new(ResourceLocation::DEFAULT_NAMESPACE, "air")
                .map_err(|source| RegistryError::InvalidId {
                referrer: "air".to_owned(),
                source,
            })?;
        let air_def = BlockDef::builder()
            .name(air.clone())
            .first_state(BlockId::AIR)
            .state_count(1)
            .build();
        let mut blocks = vec![air_def];
        let mut states = vec![BlockState::builder().block(0).build()];
        let mut by_name = HashMap::from([(air, 0)]);

        for (id, data) in self.data {
            let state_file = self.states.get(id).ok_or_else(|| {
                RegistryError::MissingBlockState {
                    block: id.to_string(),
                }
            })?;
            let block = Self::fit_u16(blocks.len())?;
            let first_state = BlockId(Self::fit_u16(states.len())?);
            let baker = BlockBaker::builder()
                .id(id)
                .data(data)
                .states(state_file)
                .block(block)
                .builder(&self)
                .build();
            let properties = baker.properties();
            let count: usize =
                properties.iter().map(|(_, v)| v.len().max(1)).product();
            let total = states.len() + count;
            if total > usize::from(u16::MAX) + 1 {
                return Err(RegistryError::TooManyStates { count: total });
            }
            let def = BlockDef::builder()
                .name(id.clone())
                .first_state(first_state)
                .state_count(Self::fit_u16(count)?)
                .properties(properties)
                .cull_same(data.cull_same)
                .build();
            states.extend(baker.bake_states(&def)?);
            blocks.push(def);
            by_name.insert(id.clone(), block);
        }

        let tags = TagExpander::builder()
            .files(self.tags)
            .blocks(&blocks)
            .by_name(&by_name)
            .state_count(states.len())
            .build()
            .expand()?;
        Ok(BlockRegistry::builder()
            .blocks(blocks)
            .states(states)
            .by_name(by_name)
            .tags(tags)
            .build())
    }
}

/// One variant rule: properties to match and the posed model.
#[derive(TypedBuilder)]
struct Rule {
    /// Property values that must match; empty matches every state.
    when: BTreeMap<String, String>,
    /// Model id.
    model: ResourceLocation,
    #[builder(default)]
    rotate_x: Quarter,
    #[builder(default)]
    rotate_y: Quarter,
}

/// Bakes all states of a single block.
#[derive(TypedBuilder)]
struct BlockBaker<'a> {
    id: &'a ResourceLocation,
    data: &'a BlockDataFile,
    states: &'a BlockStateFile,
    block: u16,
    builder: &'a RegistryBuilder<'a>,
}

impl BlockBaker<'_> {
    /// Properties in key order, as stored in [`BlockDef`].
    fn properties(&self) -> Vec<(String, Vec<String>)> {
        self.data
            .properties
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Error for content this version does not support yet.
    fn unsupported(&self, feature: &'static str) -> RegistryError {
        RegistryError::UnsupportedFeature {
            block: self.id.to_string(),
            feature,
        }
    }

    /// Bakes every state of `def`, decoded the way the registry decodes
    /// them at runtime.
    fn bake_states(
        &self,
        def: &BlockDef,
    ) -> Result<Vec<BlockState>, RegistryError> {
        let rules = self.rules()?;
        // States matching the same rule share one baked model, so each
        // rule is resolved and baked at most once.
        let mut baked: Vec<Option<BlockState>> = vec![None; rules.len()];
        let count = usize::from(def.state_count);
        let mut states = Vec::with_capacity(count);
        for offset in 0..count {
            let values: Vec<(&str, &str)> = def.state_values(offset).collect();
            let matched = rules.iter().zip(&mut baked).find(|(r, _)| {
                r.when.iter().all(|(k, v)| {
                    values.iter().any(|(pk, pv)| pk == k && pv == v)
                })
            });
            let (rule, slot) =
                matched.ok_or_else(|| RegistryError::UncoveredState {
                    block: self.id.to_string(),
                    state: values
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(","),
                })?;
            let state = match slot {
                Some(state) => state.clone(),
                None => slot.insert(self.bake_model(rule)?).clone(),
            };
            states.push(state);
        }
        Ok(states)
    }

    /// Parses the blockstate variants into ordered rules.
    fn rules(&self) -> Result<Vec<Rule>, RegistryError> {
        if self.states.multipart.is_some() {
            return Err(self.unsupported("multipart (sub-project 3)"));
        }
        let variants = self.states.variant_list().map_err(|bad| {
            RegistryError::BadVariant {
                block: self.id.to_string(),
                key: bad.key,
                reason: bad.error.to_string(),
            }
        })?;
        let mut rules = Vec::with_capacity(variants.len());
        for (key, value) in variants {
            let VariantValue::One(variant) = value else {
                return Err(
                    self.unsupported("weighted variants (sub-project 3)")
                );
            };
            let when = self.parse_key(&key)?;
            let rule = Rule::builder()
                .when(when)
                .model(variant.model)
                .rotate_x(self.quarter(variant.x)?)
                .rotate_y(self.quarter(variant.y)?)
                .build();
            rules.push(rule);
        }
        Ok(rules)
    }

    /// Parses `property=value,...` and checks every pair against the
    /// block's properties.
    fn parse_key(
        &self,
        key: &str,
    ) -> Result<BTreeMap<String, String>, RegistryError> {
        let mut when = BTreeMap::new();
        for pair in key.split(',').filter(|p| !p.is_empty()) {
            let (property, value) = pair.split_once('=').ok_or_else(|| {
                RegistryError::BadVariantKey {
                    block: self.id.to_string(),
                    key: key.to_owned(),
                }
            })?;
            let known = self
                .data
                .properties
                .get(property)
                .is_some_and(|values| values.iter().any(|v| v == value));
            if !known {
                return Err(RegistryError::UnknownPropertyValue {
                    block: self.id.to_string(),
                    property: property.to_owned(),
                    value: value.to_owned(),
                });
            }
            when.insert(property.to_owned(), value.to_owned());
        }
        Ok(when)
    }

    /// Parses a rotation angle in degrees.
    fn quarter(&self, degrees: u16) -> Result<Quarter, RegistryError> {
        Quarter::try_from(degrees).map_err(|InvalidQuarter(value)| {
            RegistryError::BadRotation {
                block: self.id.to_string(),
                value,
            }
        })
    }

    /// Texture array location of a resolved face's texture.
    fn texture(
        &self,
        texture: &ResourceLocation,
    ) -> Result<TextureRef, RegistryError> {
        self.builder.textures.get(texture).ok_or_else(|| {
            RegistryError::MissingTexture {
                block: self.id.to_string(),
                texture: texture.to_string(),
            }
        })
    }

    /// Bakes the model selected by `rule` into a state.
    fn bake_model(&self, rule: &Rule) -> Result<BlockState, RegistryError> {
        // Checked here so the error names the block, not the model.
        if !self.builder.models.contains_key(&rule.model) {
            return Err(RegistryError::MissingModel {
                referrer: self.id.to_string(),
                model: rule.model.to_string(),
            });
        }
        let model = ModelResolver {
            models: self.builder.models,
        }
        .resolve(&rule.model)?;
        let pose = Pose {
            rotate_x: rule.rotate_x,
            rotate_y: rule.rotate_y,
        };
        let mut occludes = [false; 6];
        let mut faces = Vec::new();
        let mut boxes = Vec::with_capacity(model.elements.len());
        for element in &model.elements {
            // Errors name the model that defines the element.
            let owner = model.source.as_ref().unwrap_or(&rule.model);
            let shape = ElementShape::new(element, pose, owner)?;
            for face in &element.faces {
                let (baked, hides) = shape.bake_face(face, self)?;
                if let Some(side) = hides
                    && let Some(o) = occludes.get_mut(side.index())
                {
                    *o = true;
                }
                faces.push(baked);
            }
            boxes.push(shape.bounds());
        }
        let collision = if self.data.solid {
            boxes.clone()
        } else {
            Vec::new()
        };
        let selection = if self.data.selectable {
            boxes
        } else {
            Vec::new()
        };
        Ok(BlockState::builder()
            .block(self.block)
            .layer(self.data.render_layer)
            .solid(self.data.solid)
            .faces(faces)
            .occludes(occludes)
            .collision(collision)
            .selection(selection)
            .build())
    }
}

/// One element placed in the cell: its box, rotation and the state pose.
struct ElementShape<'a> {
    /// Unrotated box in cell units.
    cell: Aabb,
    /// Element rotation, when it actually turns the box.
    rotation: Option<&'a RotationFile>,
    /// State rotation.
    pose: Pose,
}

impl<'a> ElementShape<'a> {
    /// Prepares `element` of `model` for baking under `pose`.
    fn new(
        element: &'a ResolvedElement,
        pose: Pose,
        model: &ResourceLocation,
    ) -> Result<Self, RegistryError> {
        if let Some(rotation) = &element.rotation
            && !rotation.is_valid()
        {
            return Err(RegistryError::BadElementRotation {
                model: model.to_string(),
                angle: rotation.angle.to_string(),
            });
        }
        Ok(Self {
            cell: Aabb {
                min: element.from / 16.0,
                max: element.to / 16.0,
            },
            rotation: element.rotation.as_ref().filter(|r| r.turns()),
            pose,
        })
    }

    /// Element rotation, then state pose.
    fn place(&self, p: Vec3) -> Vec3 {
        let p = self.rotation.map_or(p, |r| r.apply(p));
        self.pose.apply(p)
    }

    /// Bakes one face; also returns the side it hides when it is an
    /// opaque, boundary-flush, full face.
    fn bake_face(
        &self,
        face: &ResolvedFace,
        baker: &BlockBaker<'_>,
    ) -> Result<(BakedFace, Option<Face>), RegistryError> {
        let quad = FaceQuad::new(face.side, &self.cell);
        let corners = quad.corners.map(|c| self.place(c));
        let texture = baker.texture(&face.texture)?;
        let [u1, v1, u2, v2] = face.uv.map(|v| v / 16.0);
        let uvs = [
            Vec2::new(u1, v2),
            Vec2::new(u2, v2),
            Vec2::new(u2, v1),
            Vec2::new(u1, v1),
        ];
        let turned = face.side.rotated(self.pose.rotate_x, self.pose.rotate_y);
        let cull = face
            .cullface
            .map(|c| c.rotated(self.pose.rotate_x, self.pose.rotate_y));
        // A rotated element lies off the grid: no AO, merging or hiding.
        let aligned = self.rotation.is_none() && quad.on_boundary;
        let normal = if self.rotation.is_some() {
            let [a, b, _, d] = corners;
            (b - a).cross(d - a).normalize()
        } else {
            turned.normal().as_vec3()
        };
        // Merged quads tile the whole texture, so a custom uv opts out.
        let tile = (aligned && quad.full && face.covers_texture())
            .then(|| TileKey::new(turned, &corners, texture.base_layer));
        let hides =
            (baker.data.render_layer == Layer::Opaque && aligned && quad.full)
                .then_some(turned);
        let baked = BakedFace::builder()
            .corners(corners)
            .uvs(uvs)
            .normal(normal)
            .cull(cull)
            .ao_face(aligned.then_some(turned))
            .texture(texture)
            .tile(tile)
            .build();
        Ok((baked, hides))
    }

    /// Axis-aligned bounds of the placed element.
    fn bounds(&self) -> Aabb {
        let (min, max) = (self.cell.min, self.cell.max);
        let corners = (0..8).map(|i| {
            let pick = |bit: usize, lo: f32, hi: f32| {
                if i & bit == 0 { lo } else { hi }
            };
            self.place(Vec3::new(
                pick(1, min.x, max.x),
                pick(2, min.y, max.y),
                pick(4, min.z, max.z),
            ))
        });
        let (lo, hi) = corners.fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(p), hi.max(p)),
        );
        Aabb { min: lo, max: hi }
    }
}

/// Right-angle rotation applied to a model around the cell centre.
#[derive(Clone, Copy)]
struct Pose {
    rotate_x: Quarter,
    rotate_y: Quarter,
}

impl Pose {
    /// Rotates a point in cell units around the cell centre.
    fn apply(self, p: Vec3) -> Vec3 {
        let center = Vec3::splat(0.5);
        let p = self.rotate_x.rotate_point(Axis::X, p, center);
        self.rotate_y.rotate_point(Axis::Y, p, center)
    }
}

/// An unrotated cuboid face: corners and coverage.
#[derive(TypedBuilder)]
struct FaceQuad {
    corners: [Vec3; 4],
    on_boundary: bool,
    full: bool,
}

impl FaceQuad {
    /// Tolerance for comparing baked cell coordinates.
    const EPSILON: f32 = 1e-6;

    /// Builds the quad of `face` on box `b` (cell units).
    ///
    /// Each face has a viewer "right" vector `r` and "up" vector `u` so
    /// that `r × u` is the outward normal; corners are bottom-left,
    /// bottom-right, top-right, top-left as seen from outside.
    fn new(face: Face, b: &Aabb) -> FaceQuad {
        let (r, u) = match face {
            Face::Up => (Vec3::X, Vec3::NEG_Z),
            Face::Down => (Vec3::X, Vec3::Z),
            Face::North => (Vec3::NEG_X, Vec3::Y),
            Face::South => (Vec3::X, Vec3::Y),
            Face::East => (Vec3::NEG_Z, Vec3::Y),
            Face::West => (Vec3::Z, Vec3::Y),
        };
        let n = face.normal().as_vec3();
        // Coordinate of the box end along signed axis `d` (masked).
        let along = |d: Vec3, far: bool| -> Vec3 {
            let end = if (d.element_sum() > 0.0) == far {
                b.max
            } else {
                b.min
            };
            end * d.abs()
        };
        let corner = |right: bool, up: bool| {
            along(n, true) + along(r, right) + along(u, up)
        };
        let corners = [
            corner(false, false),
            corner(true, false),
            corner(true, true),
            corner(false, true),
        ];
        let plane = along(n, true).element_sum();
        let on_boundary = plane.abs() < FaceQuad::EPSILON
            || (plane - 1.0).abs() < FaceQuad::EPSILON;
        let spans_unit = |d: Vec3| {
            let mask = d.abs();
            (b.min * mask).element_sum().abs() < FaceQuad::EPSILON
                && ((b.max * mask).element_sum() - 1.0).abs()
                    < FaceQuad::EPSILON
        };
        FaceQuad::builder()
            .corners(corners)
            .on_boundary(on_boundary)
            .full(spans_unit(r) && spans_unit(u))
            .build()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use glam::Vec3;

    use super::*;
    use crate::{
        Aabb, BakedFace, BlockId, Face, FromJson, Layer, TextureRef,
        TextureTable, TileKey,
    };

    /// Base models shared by the tests, as MC JSON.
    const MODELS: &[(&str, &str)] = &[
        (
            "block/cube_all",
            r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
                "up":{"texture":"#all","cullface":"up"},
                "down":{"texture":"#all","cullface":"down"},
                "north":{"texture":"#all","cullface":"north"},
                "south":{"texture":"#all","cullface":"south"},
                "east":{"texture":"#all","cullface":"east"},
                "west":{"texture":"#all","cullface":"west"}}}]}"##,
        ),
        (
            "block/column",
            r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
                "up":{"texture":"#end","cullface":"up"},
                "down":{"texture":"#end","cullface":"down"},
                "north":{"texture":"#side","cullface":"north"},
                "south":{"texture":"#side","cullface":"south"},
                "east":{"texture":"#side","cullface":"east"},
                "west":{"texture":"#side","cullface":"west"}}}]}"##,
        ),
        (
            "block/slab_bottom",
            r##"{"elements":[{"from":[0,0,0],"to":[16,8,16],"faces":{
                "up":{"texture":"#all"},
                "down":{"texture":"#all","cullface":"down"},
                "north":{"texture":"#all","cullface":"north"},
                "south":{"texture":"#all","cullface":"south"},
                "east":{"texture":"#all","cullface":"east"},
                "west":{"texture":"#all","cullface":"west"}}}]}"##,
        ),
        (
            "block/cross",
            r##"{"elements":[
              {"from":[0.8,0,8],"to":[15.2,16,8],
               "rotation":{"origin":[8,8,8],"axis":"y","angle":45,"rescale":true},
               "faces":{"north":{"uv":[0,0,16,16],"texture":"#cross"},
                        "south":{"uv":[0,0,16,16],"texture":"#cross"}}},
              {"from":[8,0,0.8],"to":[8,16,15.2],
               "rotation":{"origin":[8,8,8],"axis":"y","angle":45,"rescale":true},
               "faces":{"west":{"uv":[0,0,16,16],"texture":"#cross"},
                        "east":{"uv":[0,0,16,16],"texture":"#cross"}}}]}"##,
        ),
        (
            "block/log",
            r#"{"parent":"block/column",
                "textures":{"end":"block/trunk_top","side":"block/trunk_side"}}"#,
        ),
    ];

    const TEXTURES: &[&str] = &[
        "stone",
        "dirt",
        "trunk_top",
        "trunk_side",
        "leaves",
        "grass",
    ];

    const LOG_STATES: &str = r#"{"variants":{
        "axis=y":{"model":"block/log"},
        "axis=x":{"model":"block/log","x":90,"y":90},
        "axis=z":{"model":"block/log","x":90}}}"#;

    const LOG_DATA: &str = r#"{"properties":{"axis":["y","x","z"]},
        "solid":true,"render_layer":"opaque"}"#;

    /// Content files for one registry build.
    #[derive(Default)]
    struct Fixture {
        states: BTreeMap<ResourceLocation, BlockStateFile>,
        data: BTreeMap<ResourceLocation, BlockDataFile>,
        models: HashMap<ResourceLocation, ModelFile>,
    }

    impl Fixture {
        /// The base models and nothing else.
        fn new() -> Self {
            let mut f = Self::default();
            for (id, src) in MODELS {
                f.models.insert(
                    id.parse().unwrap(),
                    ModelFile::from_json(src).unwrap(),
                );
            }
            f
        }

        /// Adds a block from its blockstate and data JSON.
        fn block(mut self, name: &str, states: &str, data: &str) -> Self {
            self.states.insert(
                name.parse().unwrap(),
                BlockStateFile::from_json(states).unwrap(),
            );
            self.data.insert(
                name.parse().unwrap(),
                BlockDataFile::from_json(data).unwrap(),
            );
            self
        }

        /// Adds a model.
        fn model(mut self, id: &str, src: &str) -> Self {
            self.models.insert(
                id.parse().unwrap(),
                ModelFile::from_json(src).unwrap(),
            );
            self
        }

        /// A single-model block whose own model binds `textures` on
        /// `parent`.
        fn simple(
            self,
            name: &str,
            parent: &str,
            textures: &str,
            data: &str,
        ) -> Self {
            let model = format!("block/{name}");
            self.model(
                &model,
                &format!(r#"{{"parent":"{parent}","textures":{textures}}}"#),
            )
            .block(
                name,
                &format!(r#"{{"variants":{{"":{{"model":"{model}"}}}}}}"#),
                data,
            )
        }

        /// A full cube block with one texture.
        fn cube(self, name: &str, texture: &str, layer: &str) -> Self {
            self.simple(
                name,
                "block/cube_all",
                &format!(r#"{{"all":"block/{texture}"}}"#),
                &format!(r#"{{"solid":true,"render_layer":"{layer}"}}"#),
            )
        }

        /// The log block with its three axes.
        fn log(self) -> Self {
            self.block("log", LOG_STATES, LOG_DATA)
        }

        /// Builds the registry.
        fn build(&self) -> Result<BlockRegistry, RegistryError> {
            RegistryBuilder::builder()
                .states(&self.states)
                .data(&self.data)
                .models(&self.models)
                .textures(&texture_table())
                .tags(&BTreeMap::new())
                .build()
                .build()
        }
    }

    /// Texture layers by id, in `TEXTURES` order.
    fn texture_table() -> TextureTable {
        TextureTable(
            TEXTURES
                .iter()
                .zip(0u16..)
                .map(|(name, layer)| {
                    (
                        format!("block/{name}").parse().unwrap(),
                        TextureRef { base_layer: layer },
                    )
                })
                .collect(),
        )
    }

    /// Texture reference of `block/<name>`.
    fn tex(name: &str) -> TextureRef {
        texture_table()
            .get(&format!("block/{name}").parse().unwrap())
            .unwrap()
    }

    /// Default state of block `name` in `r`.
    fn state<'r>(r: &'r BlockRegistry, name: &str) -> &'r crate::BlockState {
        r.state(r.default_state(r.block_by_name(name).unwrap()))
    }

    /// Air is state 0 and blocks are numbered in id order.
    #[test]
    fn air_is_state_zero_and_blocks_follow_name_order() {
        let r = Fixture::new()
            .cube("stone", "stone", "opaque")
            .cube("dirt", "dirt", "opaque")
            .build()
            .unwrap();
        assert_eq!(r.block_by_name("air"), Some(0));
        let dirt = r.block_by_name("dirt").unwrap();
        let stone = r.block_by_name("horizon:stone").unwrap();
        assert_eq!(r.default_state(dirt), BlockId(1));
        assert_eq!(r.default_state(stone), BlockId(2));
        assert_eq!(r.block(stone).name.to_string(), "horizon:stone");
        assert!(r.state(BlockId::AIR).faces.is_empty());
        assert!(!r.state(BlockId::AIR).solid);
    }

    /// Every property combination is a contiguous state.
    #[test]
    fn properties_expand_to_contiguous_states() {
        let r = Fixture::new().log().build().unwrap();
        let log = r.block_by_name("log").unwrap();
        let first = r.default_state(log);
        assert_eq!(r.block_of(first).state_count, 3);
        assert_eq!(r.property(first, "axis"), Some("y"));
        assert_eq!(r.property(BlockId(first.0 + 1), "axis"), Some("x"));
        assert_eq!(
            r.with_property(first, "axis", "z"),
            Some(BlockId(first.0 + 2))
        );
        assert_eq!(r.with_property(first, "axis", "w"), None);
        assert_eq!(r.state_count(), 4);
    }

    /// Every face of a full cube is mergeable and decodes to itself.
    #[test]
    fn full_cube_faces_carry_tile_keys() {
        let r = Fixture::new()
            .cube("stone", "stone", "opaque")
            .build()
            .unwrap();
        let s = state(&r, "stone");
        assert_eq!(s.faces.len(), 6);
        assert!(s.faces.iter().all(|f| f.tile.is_some_and(|t| {
            Some(t.side) == f.ao_face
                && t.layer == f.texture.base_layer
                && t.corners() == f.corners
                && f.uvs == TileKey::UVS
        })));
    }

    /// Rotated faces keep exact corners and differ in orientation.
    #[test]
    fn rotated_log_tiles_decode_to_baked_corners() {
        let r = Fixture::new().log().build().unwrap();
        let log = r.default_state(r.block_by_name("log").unwrap());
        let y = r.state(log).faces.clone();
        let x = r
            .state(r.with_property(log, "axis", "x").unwrap())
            .faces
            .clone();
        for f in y.iter().chain(&x) {
            assert_eq!(f.tile.map(TileKey::corners), Some(f.corners));
        }
        // Same side, different rotation: different key.
        let up = |fs: &[BakedFace]| {
            fs.iter()
                .find(|f| f.cull == Some(Face::Up))
                .and_then(|f| f.tile)
        };
        assert_ne!(
            up(&y).map(|t| t.orientation),
            up(&x).map(|t| t.orientation)
        );
    }

    /// Only faces covering a whole cell side are mergeable.
    #[test]
    fn partial_and_cross_faces_have_no_tile() {
        let r = Fixture::new()
            .simple(
                "slab",
                "block/slab_bottom",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .simple(
                "plant",
                "block/cross",
                r#"{"cross":"block/grass"}"#,
                r#"{"solid":false,"render_layer":"cutout"}"#,
            )
            .build()
            .unwrap();
        for f in &state(&r, "slab").faces {
            let full_bottom = f.normal == Vec3::NEG_Y;
            assert_eq!(f.tile.is_some(), full_bottom, "{:?}", f.normal);
        }
        assert!(state(&r, "plant").faces.iter().all(|f| f.tile.is_none()));
    }

    /// The first matching variant in file order wins.
    #[test]
    fn first_matching_variant_wins() {
        let r = Fixture::new()
            .model("block/odd_slab", r#"{"parent":"block/slab_bottom","textures":{"all":"block/stone"}}"#)
            .model("block/odd_cube", r#"{"parent":"block/cube_all","textures":{"all":"block/stone"}}"#)
            .block("odd",
                r#"{"variants":{"":{"model":"block/odd_slab"},"half=top":{"model":"block/odd_cube"}}}"#,
                r#"{"properties":{"half":["top"]},"solid":true,"render_layer":"opaque"}"#)
            .build()
            .unwrap();
        let up = state(&r, "odd").faces.iter().find(|f| f.normal == Vec3::Y);
        assert!(up.is_some_and(|f| f.cull.is_none()), "slab top face");
    }

    /// Property order in a variant key does not matter.
    #[test]
    fn variant_key_order_does_not_matter() {
        let r = Fixture::new()
            .block(
                "pair",
                r#"{"variants":{
                    "half=top,axis=x":{"model":"block/log","y":90},
                    "axis=x,half=bottom":{"model":"block/log"},
                    "axis=y":{"model":"block/log"}}}"#,
                r#"{"properties":{"axis":["x","y"],"half":["bottom","top"]},
                    "solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap();
        let first = r.default_state(r.block_by_name("pair").unwrap());
        let top_x = r.with_property(first, "half", "top").unwrap();
        assert_eq!(r.property(top_x, "axis"), Some("x"));
        // y:90 turns the side texture onto east/west; the end stays up.
        let up = r
            .state(top_x)
            .faces
            .iter()
            .find(|f| f.cull == Some(Face::Up));
        assert_eq!(up.map(|f| f.texture), Some(tex("trunk_top")));
    }

    /// A state no variant covers names the block and the state.
    #[test]
    fn uncovered_state_names_block_and_state() {
        let err = Fixture::new()
            .block("log", r#"{"variants":{"axis=y":{"model":"block/log"}}}"#,
                r#"{"properties":{"axis":["y","x"]},"solid":true,"render_layer":"opaque"}"#)
            .build()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `horizon:log`: no variant matches state `axis=x`"
        );
    }

    /// Variant keys must name declared property values.
    #[test]
    fn unknown_property_value_in_key_is_error() {
        let err = Fixture::new()
            .block("log", r#"{"variants":{"axis=w":{"model":"block/log"}}}"#,
                r#"{"properties":{"axis":["y"]},"solid":true,"render_layer":"opaque"}"#)
            .build()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `horizon:log`: unknown value `w` for property `axis`"
        );
        let err = Fixture::new()
            .block("log", r#"{"variants":{"axis":{"model":"block/log"}}}"#,
                r#"{"properties":{"axis":["y"]},"solid":true,"render_layer":"opaque"}"#)
            .build()
            .unwrap_err();
        assert!(matches!(err, RegistryError::BadVariantKey { .. }));
    }

    /// A texture missing from the array names block and texture.
    #[test]
    fn missing_texture_names_block() {
        let err = Fixture::new()
            .cube("grass", "grass_top", "opaque")
            .build()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `horizon:grass`: texture `horizon:block/grass_top` not found"
        );
    }

    /// A missing model names the block that uses it.
    #[test]
    fn missing_model_names_block() {
        let err = Fixture::new()
            .block(
                "a",
                r#"{"variants":{"":{"model":"block/nope"}}}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "`horizon:a`: model `horizon:block/nope` not found"
        );
    }

    /// Blocks need both a blockstate and a data file.
    #[test]
    fn block_needs_state_and_data_files() {
        let mut f = Fixture::new();
        f.data.insert(
            "a".parse().unwrap(),
            BlockDataFile::from_json(
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .unwrap(),
        );
        assert_eq!(
            f.build().unwrap_err(),
            RegistryError::MissingBlockState {
                block: "horizon:a".to_owned()
            }
        );
        let mut f = Fixture::new();
        f.states.insert(
            "b".parse().unwrap(),
            BlockStateFile::from_json(
                r#"{"variants":{"":{"model":"block/log"}}}"#,
            )
            .unwrap(),
        );
        assert_eq!(
            f.build().unwrap_err(),
            RegistryError::MissingBlockData {
                block: "horizon:b".to_owned()
            }
        );
    }

    /// Multipart and weighted variants are reported, not ignored.
    #[test]
    fn unsupported_blockstate_features_are_errors() {
        let data = r#"{"solid":true,"render_layer":"opaque"}"#;
        for states in [
            r#"{"multipart":[]}"#,
            r#"{"variants":{"":[{"model":"block/log"},{"model":"block/log"}]}}"#,
        ] {
            let err =
                Fixture::new().block("m", states, data).build().unwrap_err();
            assert!(
                matches!(err, RegistryError::UnsupportedFeature { .. }),
                "{err}"
            );
            assert!(err.to_string().contains("sub-project 3"), "{err}");
        }
    }

    /// State rotations other than multiples of 90 are errors.
    #[test]
    fn bad_rotation_is_error() {
        let err = Fixture::new()
            .block(
                "d",
                r#"{"variants":{"":{"model":"block/log","y":45}}}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `horizon:d`: rotation 45 is not a multiple of 90"
        );
    }

    /// An element rotation outside ±22.5/±45 is an error.
    #[test]
    fn bad_element_rotation_is_error() {
        let err = Fixture::new()
            .model(
                "block/tilted",
                r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],
                "rotation":{"origin":[8,8,8],"axis":"y","angle":30},
                "faces":{"up":{"texture":"block/stone"}}}]}"##,
            )
            .model("block/tilted_child", r#"{"parent":"block/tilted"}"#)
            .block(
                "t",
                r#"{"variants":{"":{"model":"block/tilted_child"}}}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap_err();
        // The error names the model that defines the element.
        assert_eq!(
            err,
            RegistryError::BadElementRotation {
                model: "horizon:block/tilted".to_owned(),
                angle: "30".to_owned(),
            }
        );
    }

    /// The MC cross model bakes four non-culled, AO-free quads.
    #[test]
    fn cross_model_bakes_rotated_planes() {
        let r = Fixture::new()
            .simple(
                "tall_grass",
                "block/cross",
                r#"{"cross":"block/grass"}"#,
                r#"{"solid":false,"render_layer":"cutout"}"#,
            )
            .build()
            .unwrap();
        let s = state(&r, "tall_grass");
        assert_eq!(s.faces.len(), 4);
        let near = |v: f32, targets: &[f32]| {
            targets.iter().any(|t| (v - t).abs() < 1e-5)
        };
        for f in &s.faces {
            assert!(
                f.ao_face.is_none() && f.cull.is_none() && f.tile.is_none()
            );
            for c in f.corners {
                assert!(near(c.y, &[0.0, 1.0]), "{c}");
                assert!(
                    near(c.x, &[0.05, 0.95]) && near(c.z, &[0.05, 0.95]),
                    "{c}"
                );
            }
        }
        assert!(s.collision.is_empty());
        let bounds = Aabb {
            min: Vec3::new(0.05, 0.0, 0.05),
            max: Vec3::new(0.95, 1.0, 0.95),
        };
        assert!(
            s.selection
                .iter()
                .all(|b| (b.min - bounds.min).length() < 1e-5
                    && (b.max - bounds.max).length() < 1e-5),
            "{:?}",
            s.selection
        );
    }

    /// A malformed variant value names the block, the key and the bad id.
    #[test]
    fn bad_variant_value_names_key_and_value() {
        let err = Fixture::new()
            .block(
                "log",
                r#"{"variants":{"axis=y":{"model":"Horizon:Stone"}}}"#,
                r#"{"properties":{"axis":["y"]},"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap_err()
            .to_string();
        assert!(err.contains("horizon:log"), "{err}");
        assert!(err.contains("`axis=y`"), "{err}");
        assert!(err.contains("Horizon:Stone"), "{err}");
    }

    /// Explicit uv maps to the corners bottom-left .. top-left.
    #[test]
    fn explicit_uv_maps_to_corners() {
        let r = Fixture::new()
            .model(
                "block/quarter",
                r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
                "faces":{"up":{"texture":"block/stone","uv":[0,0,8,8]}}}]}"#,
            )
            .block(
                "q",
                r#"{"variants":{"":{"model":"block/quarter"}}}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap();
        let face = &state(&r, "q").faces[0];
        assert_eq!(
            face.uvs.map(|v| v.to_array()),
            [[0.0, 0.5], [0.5, 0.5], [0.5, 0.0], [0.0, 0.0]]
        );
        // Merged quads tile the whole texture, so a custom uv never merges.
        assert!(face.tile.is_none());
    }

    /// Full opaque cubes hide every side; a slab only its bottom.
    #[test]
    fn full_cube_occludes_all_sides_slab_only_bottom() {
        let r = Fixture::new()
            .cube("stone", "stone", "opaque")
            .simple(
                "slab",
                "block/slab_bottom",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap();
        assert_eq!(state(&r, "stone").occludes, [true; 6]);
        assert!(state(&r, "stone").is_full_occluder());
        let mut expected = [false; 6];
        expected[Face::Down.index()] = true;
        assert_eq!(state(&r, "slab").occludes, expected);
    }

    /// Cutout cubes hide nothing.
    #[test]
    fn cutout_cube_occludes_nothing() {
        let r = Fixture::new()
            .cube("leaves", "leaves", "cutout")
            .build()
            .unwrap();
        assert_eq!(state(&r, "leaves").occludes, [false; 6]);
        assert_eq!(state(&r, "leaves").layer, Layer::Cutout);
    }

    /// A log lying along x shows its end texture east.
    #[test]
    fn column_rotated_for_axis_x_has_end_texture_on_east() {
        let r = Fixture::new().log().build().unwrap();
        let log = r.default_state(r.block_by_name("log").unwrap());
        let s = r.state(r.with_property(log, "axis", "x").unwrap());
        let east = s.faces.iter().find(|f| f.cull == Some(Face::East));
        assert_eq!(east.map(|f| f.texture), Some(tex("trunk_top")));
        let up = s.faces.iter().find(|f| f.cull == Some(Face::Up));
        assert_eq!(up.map(|f| f.texture), Some(tex("trunk_side")));
        // Rotated faces keep their normal and AO side consistent.
        assert!(s.faces.iter().all(|f| {
            f.cull.is_some_and(|c| c.normal().as_vec3() == f.normal)
                && f.ao_face == f.cull
        }));
    }

    /// An orientable block facing east shows its front east.
    #[test]
    fn orientable_facing_east_has_front_on_east() {
        let r = Fixture::new()
            .model("block/orientable", r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
                "north":{"texture":"#front","cullface":"north"},
                "south":{"texture":"#side","cullface":"south"}}}]}"##)
            .model("block/carved", r#"{"parent":"block/orientable",
                "textures":{"front":"block/trunk_top","side":"block/trunk_side"}}"#)
            .block("carved", r#"{"variants":{
                "facing=north":{"model":"block/carved"},
                "facing=east":{"model":"block/carved","y":90}}}"#,
                r#"{"properties":{"facing":["north","east"]},"solid":true,"render_layer":"opaque"}"#)
            .build()
            .unwrap();
        let first = r.default_state(r.block_by_name("carved").unwrap());
        let east = r.with_property(first, "facing", "east").unwrap();
        let front = r
            .state(east)
            .faces
            .iter()
            .find(|f| f.texture == tex("trunk_top"));
        assert_eq!(front.and_then(|f| f.cull), Some(Face::East));
    }

    /// Every face winds counter-clockwise seen from outside.
    #[test]
    fn faces_wind_counter_clockwise_from_outside() {
        let r = Fixture::new().log().build().unwrap();
        for i in 0..r.state_count() {
            let id = BlockId(u16::try_from(i).unwrap());
            for f in &r.state(id).faces {
                let [a, b, _, d] = f.corners;
                let n = (b - a).cross(d - a).normalize();
                assert!((n - f.normal).length() < 1e-5, "{f:?}");
            }
        }
    }

    /// A slab collides with its lower half only.
    #[test]
    fn slab_collision_is_half_height() {
        let r = Fixture::new()
            .simple(
                "slab",
                "block/slab_bottom",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap();
        let half = Aabb {
            min: Vec3::ZERO,
            max: Vec3::new(1.0, 0.5, 1.0),
        };
        assert_eq!(state(&r, "slab").collision, vec![half]);
        assert_eq!(state(&r, "slab").selection, vec![half]);
    }

    /// Non-solid blocks are targetable but do not collide.
    #[test]
    fn non_solid_block_has_selection_but_no_collision() {
        let r = Fixture::new()
            .simple("water", "block/cube_all", r#"{"all":"block/stone"}"#,
                r#"{"solid":false,"render_layer":"translucent","cull_same":true}"#)
            .build()
            .unwrap();
        let id = r.default_state(r.block_by_name("water").unwrap());
        assert!(r.state(id).collision.is_empty());
        assert_eq!(r.state(id).selection, vec![Aabb::FULL]);
        assert!(r.block_of(id).cull_same);
    }

    /// Unselectable blocks have no selection box.
    #[test]
    fn unselectable_block_has_no_selection_box() {
        let r = Fixture::new()
            .simple("water", "block/cube_all", r#"{"all":"block/stone"}"#,
                r#"{"solid":false,"selectable":false,"render_layer":"translucent"}"#)
            .build()
            .unwrap();
        assert!(state(&r, "water").selection.is_empty());
        assert!(state(&r, "water").collision.is_empty());
    }

    /// Placing a log follows the clicked face's axis.
    #[test]
    fn placement_axis_follows_hit_normal() {
        let r = Fixture::new().log().build().unwrap();
        let log = r.block_by_name("log").unwrap();
        let id = r.placement_state(log, Face::East, Vec3::NEG_Z);
        assert_eq!(r.property(id, "axis"), Some("x"));
        let id = r.placement_state(log, Face::Up, Vec3::NEG_Z);
        assert_eq!(r.property(id, "axis"), Some("y"));
    }

    /// Placed blocks face the player.
    #[test]
    fn placement_facing_opposes_look() {
        let r = Fixture::new()
            .block(
                "carved",
                r#"{"variants":{"":{"model":"block/log"}}}"#,
                r#"{"properties":{"facing":["north","south","east","west"]},
                    "solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap();
        let b = r.block_by_name("carved").unwrap();
        let id = r.placement_state(b, Face::Up, Vec3::new(0.1, -0.5, -1.0));
        assert_eq!(r.property(id, "facing"), Some("south"));
        let id = r.placement_state(b, Face::Up, Vec3::new(1.0, 0.0, 0.2));
        assert_eq!(r.property(id, "facing"), Some("west"));
    }

    /// Clicking an underside places a top slab.
    #[test]
    fn placement_half_top_when_clicking_underside() {
        let r = Fixture::new()
            .block("slab", r#"{"variants":{"":{"model":"block/log"}}}"#,
                r#"{"properties":{"half":["bottom","top"]},"solid":true,"render_layer":"opaque"}"#)
            .build()
            .unwrap();
        let b = r.block_by_name("slab").unwrap();
        let id = r.placement_state(b, Face::Down, Vec3::Y);
        assert_eq!(r.property(id, "half"), Some("top"));
        let id = r.placement_state(b, Face::Up, Vec3::NEG_Y);
        assert_eq!(r.property(id, "half"), Some("bottom"));
    }

    /// Unknown state ids resolve to air.
    #[test]
    fn out_of_range_state_is_air() {
        let r = Fixture::new().build().unwrap();
        assert!(r.state(BlockId(999)).faces.is_empty());
        assert!(r.same_block(BlockId(999), BlockId::AIR));
    }
}
