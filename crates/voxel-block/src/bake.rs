//! Bakes block, model and texture files into a [`BlockRegistry`].

use std::collections::{BTreeMap, HashMap};

use glam::{Vec2, Vec3};
use typed_builder::TypedBuilder;

use crate::{
    Aabb, Axis, BakedFace, BlockDef, BlockFile, BlockId, BlockRegistry,
    BlockState, Face, InvalidQuarter, Layer, ModelFile, Quarter, RegistryError,
    Shape, TextureRef, TextureTable, TileKey,
};

/// Inputs of a registry build: every loaded content file.
pub struct RegistryBuilder<'a> {
    /// Block files by file stem; iteration order assigns state ids.
    pub blocks: &'a BTreeMap<String, BlockFile>,
    /// Model files by file stem.
    pub models: &'a HashMap<String, ModelFile>,
    /// Texture array locations by texture name.
    pub textures: &'a TextureTable,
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
    /// Returns the first [`RegistryError`] found, naming the block file.
    pub fn build(self) -> Result<BlockRegistry, RegistryError> {
        let air_def = BlockDef::builder()
            .name("air".to_owned())
            .first_state(BlockId::AIR)
            .state_count(1)
            .build();
        let mut blocks = vec![air_def];
        let mut states = vec![BlockState::builder().block(0).build()];
        let mut by_name = HashMap::from([("air".to_owned(), 0)]);

        for (name, file) in self.blocks {
            let block = Self::fit_u16(blocks.len())?;
            let first_state = BlockId(Self::fit_u16(states.len())?);
            let baker = BlockBaker::builder()
                .name(name)
                .file(file)
                .block(block)
                .builder(&self)
                .build();
            let baked = baker.bake_states()?;
            let total = states.len() + baked.len();
            if total > usize::from(u16::MAX) + 1 {
                return Err(RegistryError::TooManyStates { count: total });
            }
            let def = BlockDef::builder()
                .name(name.clone())
                .first_state(first_state)
                .state_count(Self::fit_u16(baked.len())?)
                .properties(baker.properties())
                .cull_same(file.cull_same)
                .build();
            states.extend(baked);
            blocks.push(def);
            by_name.insert(name.clone(), block);
        }

        Ok(BlockRegistry {
            blocks,
            states,
            by_name,
        })
    }
}

/// One resolved variant rule: properties to match and the model pose.
#[derive(TypedBuilder)]
struct Rule<'a> {
    #[builder(default)]
    when: Option<&'a BTreeMap<String, String>>,
    model: &'a str,
    #[builder(default)]
    rotate_x: Quarter,
    #[builder(default)]
    rotate_y: Quarter,
}

/// Bakes all states of a single block file.
#[derive(TypedBuilder)]
struct BlockBaker<'a> {
    name: &'a str,
    file: &'a BlockFile,
    block: u16,
    builder: &'a RegistryBuilder<'a>,
}

impl BlockBaker<'_> {
    /// The two diagonal planes of a cross model, each drawn from both sides.
    const CROSS_QUADS: [[Vec3; 4]; 4] = [
        [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(0.0, 1.0, 0.0),
        ],
        [
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 1.0),
        ],
        [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(0.0, 1.0, 1.0),
        ],
        [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 0.0),
        ],
    ];

    /// Texture coordinates of a full quad: bottom-left, bottom-right,
    /// top-right, top-left.
    const FULL_UVS: [Vec2; 4] = [
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 0.0),
    ];

    /// Properties in key order, as stored in [`BlockDef`].
    fn properties(&self) -> Vec<(String, Vec<String>)> {
        self.file
            .properties
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Expands every property combination and bakes its model.
    fn bake_states(&self) -> Result<Vec<BlockState>, RegistryError> {
        let rules = self.rules()?;
        let props = &self.file.properties;
        let count: usize = props.values().map(|v| v.len().max(1)).product();
        let mut states = Vec::with_capacity(count);
        for offset in 0..count {
            // Mixed-radix decode: the first property varies fastest.
            let mut rest = offset;
            let values: Vec<(&str, &str)> = props
                .iter()
                .map(|(k, vals)| {
                    let len = vals.len().max(1);
                    let value = vals.get(rest % len).map_or("", String::as_str);
                    rest /= len;
                    (k.as_str(), value)
                })
                .collect();
            let rule = rules
                .iter()
                .find(|r| {
                    r.when.is_none_or(|when| {
                        when.iter().all(|(k, v)| {
                            values.iter().any(|(pk, pv)| pk == k && pv == v)
                        })
                    })
                })
                .ok_or_else(|| RegistryError::UncoveredState {
                    block: self.name.to_owned(),
                    state: values
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(","),
                })?;
            states.push(self.bake_model(rule)?);
        }
        Ok(states)
    }

    /// Resolves `model`/`variants` into ordered rules and validates them.
    fn rules(&self) -> Result<Vec<Rule<'_>>, RegistryError> {
        let file = self.file;
        match (&file.model, file.variants.is_empty()) {
            (Some(model), true) => {
                Ok(vec![Rule::builder().model(model).build()])
            }
            (None, false) => file
                .variants
                .iter()
                .map(|v| {
                    self.check_when(&v.when)?;
                    Ok(Rule::builder()
                        .when(Some(&v.when))
                        .model(&v.model)
                        .rotate_x(self.quarter(v.rotate_x)?)
                        .rotate_y(self.quarter(v.rotate_y)?)
                        .build())
                })
                .collect(),
            _ => Err(RegistryError::ModelAndVariants {
                block: self.name.to_owned(),
            }),
        }
    }

    /// Ensures every `when` entry names a declared property value.
    fn check_when(
        &self,
        when: &BTreeMap<String, String>,
    ) -> Result<(), RegistryError> {
        for (property, value) in when {
            let known = self
                .file
                .properties
                .get(property)
                .is_some_and(|values| values.contains(value));
            if !known {
                return Err(RegistryError::UnknownPropertyValue {
                    block: self.name.to_owned(),
                    property: property.clone(),
                    value: value.clone(),
                });
            }
        }
        Ok(())
    }

    /// Parses a rotation angle in degrees.
    fn quarter(&self, degrees: u16) -> Result<Quarter, RegistryError> {
        Quarter::try_from(degrees).map_err(|InvalidQuarter(value)| {
            RegistryError::BadRotation {
                block: self.name.to_owned(),
                value,
            }
        })
    }

    /// Selection boxes, or none when the block cannot be targeted.
    fn selection(&self, boxes: Vec<Aabb>) -> Vec<Aabb> {
        if self.file.selectable {
            boxes
        } else {
            Vec::new()
        }
    }

    /// Resolves a model texture slot to its array location.
    fn texture(&self, slot: &str) -> Result<TextureRef, RegistryError> {
        let name = self.file.textures.get(slot).ok_or_else(|| {
            RegistryError::MissingTextureSlot {
                block: self.name.to_owned(),
                slot: slot.to_owned(),
            }
        })?;
        self.builder.textures.get(name).ok_or_else(|| {
            RegistryError::MissingTexture {
                block: self.name.to_owned(),
                texture: name.clone(),
            }
        })
    }

    /// Bakes the model selected by `rule` into a state.
    fn bake_model(&self, rule: &Rule<'_>) -> Result<BlockState, RegistryError> {
        let model = self.builder.models.get(rule.model).ok_or_else(|| {
            RegistryError::MissingModel {
                block: self.name.to_owned(),
                model: rule.model.to_owned(),
            }
        })?;
        let pose = Pose {
            rotate_x: rule.rotate_x,
            rotate_y: rule.rotate_y,
        };
        let state = BlockState::builder()
            .block(self.block)
            .layer(self.file.layer)
            .solid(self.file.solid);
        match &model.shape {
            Shape::Cuboid { from, to, faces } => {
                let cell = Aabb {
                    min: Vec3::from(from.map(f32::from)) / 16.0,
                    max: Vec3::from(to.map(f32::from)) / 16.0,
                };
                let mut occludes = [false; 6];
                let mut baked = Vec::with_capacity(faces.len());
                for (face, face_file) in faces {
                    let quad = FaceQuad::new(*face, &cell);
                    let turned = face.rotated(pose.rotate_x, pose.rotate_y);
                    // Only an opaque, boundary-flush, full face can hide
                    // the neighbour's face on that side.
                    let hides = self.file.layer == Layer::Opaque
                        && quad.on_boundary
                        && quad.full;
                    if hides && let Some(o) = occludes.get_mut(turned.index()) {
                        *o = true;
                    }
                    let corners = quad.corners.map(|c| pose.apply(c));
                    let texture = self.texture(&face_file.texture)?;
                    // Faces covering a whole side can merge with equal
                    // neighbours into one tiled quad.
                    let tile = (quad.on_boundary && quad.full).then(|| {
                        TileKey::new(turned, &corners, texture.base_layer)
                    });
                    baked.push(
                        BakedFace::builder()
                            .corners(corners)
                            .uvs(quad.uvs)
                            .normal(turned.normal().as_vec3())
                            .cull(face_file.cull.then_some(turned))
                            .ao_face(quad.on_boundary.then_some(turned))
                            .texture(texture)
                            .tile(tile)
                            .build(),
                    );
                }
                let turned_box = pose.apply_box(&cell);
                let collision = if self.file.solid {
                    vec![turned_box]
                } else {
                    Vec::new()
                };
                Ok(state
                    .faces(baked)
                    .occludes(occludes)
                    .collision(collision)
                    .selection(self.selection(vec![turned_box]))
                    .build())
            }
            Shape::Cross { texture } => {
                let texture = self.texture(texture)?;
                let faces = BlockBaker::CROSS_QUADS
                    .iter()
                    .map(|corners| {
                        let corners = corners.map(|c| pose.apply(c));
                        let [a, b, _, d] = corners;
                        BakedFace::builder()
                            .corners(corners)
                            .uvs(BlockBaker::FULL_UVS)
                            .normal((b - a).cross(d - a).normalize())
                            .texture(texture)
                            .build()
                    })
                    .collect();
                let selection = Aabb {
                    min: Vec3::new(0.15, 0.0, 0.15),
                    max: Vec3::new(0.85, 1.0, 0.85),
                };
                Ok(state
                    .faces(faces)
                    .selection(self.selection(vec![pose.apply_box(&selection)]))
                    .build())
            }
        }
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

    /// Rotates a box and re-normalises its corners.
    fn apply_box(self, b: &Aabb) -> Aabb {
        let (p, q) = (self.apply(b.min), self.apply(b.max));
        Aabb {
            min: p.min(q),
            max: p.max(q),
        }
    }
}

/// An unrotated cuboid face: corners, texture coordinates and coverage.
#[derive(TypedBuilder)]
struct FaceQuad {
    corners: [Vec3; 4],
    uvs: [Vec2; 4],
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
    /// bottom-right, top-right, top-left as seen from outside, and
    /// textures are never mirrored.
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
        // Offset turns a negative axis into a 0..1 coordinate.
        let shift = |d: Vec3| if d.element_sum() < 0.0 { 1.0 } else { 0.0 };
        let uvs = corners.map(|p| {
            Vec2::new(r.dot(p) + shift(r), 1.0 - (u.dot(p) + shift(u)))
        });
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
            .uvs(uvs)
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
    use crate::FromRon;
    use crate::{
        Aabb, BakedFace, BlockFile, BlockId, Face, Layer, ModelFile,
        TextureRef, TextureTable, TileKey,
    };

    const MODELS: &[(&str, &str)] = &[
        (
            "cube_all",
            r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {
                Up: (texture: "all", cull: true),
                Down: (texture: "all", cull: true),
                North: (texture: "all", cull: true),
                South: (texture: "all", cull: true),
                East: (texture: "all", cull: true),
                West: (texture: "all", cull: true)}))"#,
        ),
        (
            "column",
            r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {
                Up: (texture: "end", cull: true),
                Down: (texture: "end", cull: true),
                North: (texture: "side", cull: true),
                South: (texture: "side", cull: true),
                East: (texture: "side", cull: true),
                West: (texture: "side", cull: true)}))"#,
        ),
        (
            "slab_bottom",
            r#"(shape: Cuboid(from: (0,0,0), to: (16,8,16), faces: {
                Up: (texture: "all", cull: false),
                Down: (texture: "all", cull: true),
                North: (texture: "all", cull: true),
                South: (texture: "all", cull: true),
                East: (texture: "all", cull: true),
                West: (texture: "all", cull: true)}))"#,
        ),
        ("cross", r#"(shape: Cross(texture: "plant"))"#),
    ];

    const TEXTURES: &[&str] = &[
        "stone",
        "dirt",
        "trunk_top",
        "trunk_side",
        "leaves",
        "grass",
    ];

    const LOG: &str = r#"(properties: {"axis": ["y", "x", "z"]},
        variants: [
          (when: {"axis": "y"}, model: "column"),
          (when: {"axis": "x"}, model: "column", rotate_x: 90, rotate_y: 90),
          (when: {"axis": "z"}, model: "column", rotate_x: 90)],
        textures: {"end": "trunk_top", "side": "trunk_side"},
        solid: true, layer: Opaque)"#;

    fn cube(texture: &str, layer: &str) -> String {
        format!(
            r#"(model: "cube_all", textures: {{"all": "{texture}"}},
                solid: true, layer: {layer})"#
        )
    }

    fn texture_table() -> TextureTable {
        TextureTable(
            TEXTURES
                .iter()
                .zip(0u16..)
                .map(|(name, layer)| {
                    let r = TextureRef { base_layer: layer };
                    ((*name).to_owned(), r)
                })
                .collect(),
        )
    }

    fn build_with(
        blocks: &[(&str, &str)],
    ) -> Result<BlockRegistry, RegistryError> {
        let blocks: BTreeMap<String, BlockFile> = blocks
            .iter()
            .map(|(n, src)| {
                ((*n).to_owned(), BlockFile::from_ron(src).unwrap())
            })
            .collect();
        let models: HashMap<String, ModelFile> = MODELS
            .iter()
            .map(|(n, src)| {
                ((*n).to_owned(), ModelFile::from_ron(src).unwrap())
            })
            .collect();
        let textures = texture_table();
        RegistryBuilder {
            blocks: &blocks,
            models: &models,
            textures: &textures,
        }
        .build()
    }

    fn tex(name: &str) -> TextureRef {
        texture_table().get(name).unwrap()
    }

    #[test]
    fn air_is_state_zero_and_blocks_follow_name_order() {
        let r = build_with(&[
            ("stone", &cube("stone", "Opaque")),
            ("dirt", &cube("dirt", "Opaque")),
        ])
        .unwrap();
        assert_eq!(r.block_by_name("air"), Some(0));
        let dirt = r.block_by_name("dirt").unwrap();
        let stone = r.block_by_name("stone").unwrap();
        assert_eq!(r.default_state(dirt), BlockId(1));
        assert_eq!(r.default_state(stone), BlockId(2));
        assert!(r.state(BlockId::AIR).faces.is_empty());
        assert!(!r.state(BlockId::AIR).solid);
    }

    #[test]
    fn properties_expand_to_contiguous_states() {
        let r = build_with(&[("log", LOG)]).unwrap();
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
        let r = build_with(&[("stone", &cube("stone", "Opaque"))]).unwrap();
        let s = r.state(r.default_state(r.block_by_name("stone").unwrap()));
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
        let r = build_with(&[("log", LOG)]).unwrap();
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
        let slab = r#"(model: "slab_bottom", textures: {"all": "stone"},
            solid: true, layer: Opaque)"#;
        let cross = r#"(model: "cross", textures: {"plant": "grass"},
            solid: false, layer: Cutout)"#;
        let r = build_with(&[("slab", slab), ("plant", cross)]).unwrap();
        let state = |name: &str| {
            r.state(r.default_state(r.block_by_name(name).unwrap()))
        };
        for f in &state("slab").faces {
            let full_bottom = f.normal == Vec3::NEG_Y;
            assert_eq!(f.tile.is_some(), full_bottom, "{:?}", f.normal);
        }
        assert!(state("plant").faces.iter().all(|f| f.tile.is_none()));
    }

    #[test]
    fn first_matching_variant_wins() {
        let src = r#"(variants: [
              (when: {}, model: "slab_bottom"),
              (when: {}, model: "cube_all")],
            textures: {"all": "stone"}, solid: true, layer: Opaque)"#;
        let r = build_with(&[("odd", src)]).unwrap();
        let id = r.default_state(r.block_by_name("odd").unwrap());
        let up = r.state(id).faces.iter().find(|f| f.normal == Vec3::Y);
        assert!(up.is_some_and(|f| f.cull.is_none()), "slab top face");
    }

    #[test]
    fn uncovered_state_names_block_and_state() {
        let src = r#"(properties: {"axis": ["y", "x"]},
            variants: [(when: {"axis": "y"}, model: "column")],
            textures: {"end": "trunk_top", "side": "trunk_side"},
            solid: true, layer: Opaque)"#;
        let err = build_with(&[("log", src)]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `log`: no variant matches state `axis=x`"
        );
    }

    #[test]
    fn unknown_property_value_in_when_is_error() {
        let src = r#"(properties: {"axis": ["y"]},
            variants: [(when: {"axis": "w"}, model: "column")],
            textures: {"end": "trunk_top", "side": "trunk_side"},
            solid: true, layer: Opaque)"#;
        let err = build_with(&[("log", src)]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `log`: unknown value `w` for property `axis`"
        );
    }

    #[test]
    fn missing_texture_names_block() {
        let err =
            build_with(&[("grass", &cube("grass_top", "Opaque"))]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `grass`: texture `grass_top` not found"
        );
    }

    #[test]
    fn missing_model_and_slot_are_errors() {
        let src =
            r#"(model: "nope", textures: {}, solid: true, layer: Opaque)"#;
        let err = build_with(&[("a", src)]).unwrap_err();
        assert_eq!(err.to_string(), "block `a`: model `nope` not found");
        let src =
            r#"(model: "cube_all", textures: {}, solid: true, layer: Opaque)"#;
        let err = build_with(&[("b", src)]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `b`: texture slot `all` not defined"
        );
    }

    #[test]
    fn model_and_variants_are_exclusive() {
        let src = r#"(textures: {}, solid: true, layer: Opaque)"#;
        let err = build_with(&[("c", src)]).unwrap_err();
        assert!(matches!(err, RegistryError::ModelAndVariants { .. }));
    }

    #[test]
    fn bad_rotation_is_error() {
        let src = r#"(variants: [(model: "column", rotate_y: 45)],
            textures: {"end": "trunk_top", "side": "trunk_side"},
            solid: true, layer: Opaque)"#;
        let err = build_with(&[("d", src)]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "block `d`: rotation 45 is not a multiple of 90"
        );
    }

    #[test]
    fn full_cube_occludes_all_sides_slab_only_bottom() {
        let r = build_with(&[
            ("stone", &cube("stone", "Opaque")),
            (
                "slab",
                r#"(model: "slab_bottom", textures: {"all": "stone"},
                    solid: true, layer: Opaque)"#,
            ),
        ])
        .unwrap();
        let stone = r.default_state(r.block_by_name("stone").unwrap());
        assert_eq!(r.state(stone).occludes, [true; 6]);
        assert!(r.state(stone).is_full_occluder());
        let slab = r.default_state(r.block_by_name("slab").unwrap());
        let mut expected = [false; 6];
        expected[Face::Down.index()] = true;
        assert_eq!(r.state(slab).occludes, expected);
    }

    #[test]
    fn cutout_cube_occludes_nothing() {
        let r = build_with(&[("leaves", &cube("leaves", "Cutout"))]).unwrap();
        let id = r.default_state(r.block_by_name("leaves").unwrap());
        assert_eq!(r.state(id).occludes, [false; 6]);
        assert_eq!(r.state(id).layer, Layer::Cutout);
    }

    #[test]
    fn column_rotated_for_axis_x_has_end_texture_on_east() {
        let r = build_with(&[("log", LOG)]).unwrap();
        let log = r.default_state(r.block_by_name("log").unwrap());
        let x = r.with_property(log, "axis", "x").unwrap();
        let state = r.state(x);
        let east = state.faces.iter().find(|f| f.cull == Some(Face::East));
        assert_eq!(east.map(|f| f.texture), Some(tex("trunk_top")));
        let up = state.faces.iter().find(|f| f.cull == Some(Face::Up));
        assert_eq!(up.map(|f| f.texture), Some(tex("trunk_side")));
        // Rotated faces keep their normal and AO side consistent.
        assert!(state.faces.iter().all(|f| {
            f.cull.is_some_and(|c| c.normal().as_vec3() == f.normal)
                && f.ao_face == f.cull
        }));
    }

    #[test]
    fn faces_wind_counter_clockwise_from_outside() {
        let r = build_with(&[("log", LOG)]).unwrap();
        for i in 0..r.state_count() {
            let id = BlockId(u16::try_from(i).unwrap());
            for f in &r.state(id).faces {
                let [a, b, _, d] = f.corners;
                let n = (b - a).cross(d - a).normalize();
                assert!((n - f.normal).length() < 1e-5, "{f:?}");
            }
        }
    }

    #[test]
    fn slab_collision_is_half_height() {
        let r = build_with(&[(
            "slab",
            r#"(model: "slab_bottom", textures: {"all": "stone"},
                solid: true, layer: Opaque)"#,
        )])
        .unwrap();
        let id = r.default_state(r.block_by_name("slab").unwrap());
        let half = Aabb {
            min: Vec3::ZERO,
            max: Vec3::new(1.0, 0.5, 1.0),
        };
        assert_eq!(r.state(id).collision, vec![half]);
        assert_eq!(r.state(id).selection, vec![half]);
    }

    #[test]
    fn non_solid_block_has_selection_but_no_collision() {
        let src = r#"(model: "cube_all", textures: {"all": "stone"},
            solid: false, layer: Translucent, cull_same: true)"#;
        let r = build_with(&[("water", src)]).unwrap();
        let id = r.default_state(r.block_by_name("water").unwrap());
        assert!(r.state(id).collision.is_empty());
        assert_eq!(r.state(id).selection, vec![Aabb::FULL]);
        assert!(r.block_of(id).cull_same);
    }

    #[test]
    fn unselectable_block_has_no_selection_box() {
        let src = r#"(model: "cube_all", textures: {"all": "stone"},
            solid: false, selectable: false, layer: Translucent)"#;
        let r = build_with(&[("water", src)]).unwrap();
        let id = r.default_state(r.block_by_name("water").unwrap());
        assert!(r.state(id).selection.is_empty());
        assert!(r.state(id).collision.is_empty());
    }

    #[test]
    fn cross_has_no_collision_and_no_ao() {
        let src = r#"(model: "cross", textures: {"plant": "grass"},
            solid: false, layer: Cutout)"#;
        let r = build_with(&[("tall_grass", src)]).unwrap();
        let s =
            r.state(r.default_state(r.block_by_name("tall_grass").unwrap()));
        assert_eq!(s.faces.len(), 4);
        assert!(
            s.faces
                .iter()
                .all(|f| f.ao_face.is_none() && f.cull.is_none())
        );
        assert!(s.collision.is_empty());
        assert_eq!(s.selection.len(), 1);
    }

    #[test]
    fn placement_axis_follows_hit_normal() {
        let r = build_with(&[("log", LOG)]).unwrap();
        let log = r.block_by_name("log").unwrap();
        let id = r.placement_state(log, Face::East, Vec3::NEG_Z);
        assert_eq!(r.property(id, "axis"), Some("x"));
        let id = r.placement_state(log, Face::Up, Vec3::NEG_Z);
        assert_eq!(r.property(id, "axis"), Some("y"));
    }

    #[test]
    fn placement_facing_opposes_look() {
        let src = r#"(properties: {"facing": ["north","south","east","west"]},
            variants: [(model: "cube_all")],
            textures: {"all": "stone"}, solid: true, layer: Opaque)"#;
        let r = build_with(&[("carved", src)]).unwrap();
        let b = r.block_by_name("carved").unwrap();
        let id = r.placement_state(b, Face::Up, Vec3::new(0.1, -0.5, -1.0));
        assert_eq!(r.property(id, "facing"), Some("south"));
        let id = r.placement_state(b, Face::Up, Vec3::new(1.0, 0.0, 0.2));
        assert_eq!(r.property(id, "facing"), Some("west"));
    }

    #[test]
    fn placement_half_top_when_clicking_underside() {
        let src = r#"(properties: {"half": ["bottom", "top"]},
            variants: [(model: "slab_bottom")],
            textures: {"all": "stone"}, solid: true, layer: Opaque)"#;
        let r = build_with(&[("slab", src)]).unwrap();
        let b = r.block_by_name("slab").unwrap();
        let id = r.placement_state(b, Face::Down, Vec3::Y);
        assert_eq!(r.property(id, "half"), Some("top"));
        let id = r.placement_state(b, Face::Up, Vec3::NEG_Y);
        assert_eq!(r.property(id, "half"), Some("bottom"));
    }

    #[test]
    fn out_of_range_state_is_air() {
        let r = build_with(&[]).unwrap();
        assert!(r.state(BlockId(999)).faces.is_empty());
        assert!(r.same_block(BlockId(999), BlockId::AIR));
    }
}
