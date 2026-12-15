//! Bakes block data, blockstate, model and texture files into a
//! [`BlockRegistry`].

mod item;
mod rules;

pub use item::ItemElementBaker;

use std::collections::{BTreeMap, HashMap};

use glam::{Vec2, Vec3};
use typed_builder::TypedBuilder;

use crate::coverage::{LightShapePool, SurfaceRect};
use crate::paint::PaintPalette;
use crate::resolve::{ModelResolver, ResolvedElement, ResolvedFace};
use crate::schema::{
    BlockDataFile, BlockStateFile, ModelFile, RotationFile, TagFile,
    VariantModel,
};
use crate::tags::{TagExpander, TagTable};
use crate::{
    Aabb, Axis, BakedFace, BlockDef, BlockId, BlockRegistry, BlockState, Face,
    FacePaint, InvalidQuarter, Layer, LightEmission, Quarter, RegistryError,
    ResourceLocation, TextureRef, TextureTable, TileKey,
};

/// Inputs of a registry build: every loaded content file by id.
#[derive(TypedBuilder)]
pub struct RegistryBuilder<'a> {
    /// Blockstate files; every block needs one.
    pub states: &'a BTreeMap<ResourceLocation, BlockStateFile>,
    /// Block data files; their ids define the block set and, in order,
    /// the state ids.
    pub data: &'a BTreeMap<ResourceLocation, BlockDataFile>,
    /// Full-detail plant bounds in atlas order. No images are needed on a server.
    #[builder(default)]
    pub plant_shapes: &'a [[u8; 6]],
    /// Model files.
    pub models: &'a HashMap<ResourceLocation, ModelFile>,
    /// Texture array locations by texture id.
    pub textures: &'a TextureTable,
    /// Block tag files.
    pub tags: &'a BTreeMap<ResourceLocation, TagFile>,
    /// Fluid texture array locations, which flowing fluid surfaces sample instead of
    /// the block array.
    #[builder(default)]
    pub fluid_textures: Option<&'a TextureTable>,
}

impl RegistryBuilder<'_> {
    /// Built-in block tag for walls that do not pull falling water downward.
    const ICE_TAG: &str = "horizon:ice";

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
            .hardness(crate::Hardness::ZERO)
            .name(air.clone())
            .first_state(BlockId::AIR)
            .state_count(1)
            .build();
        let plant_shapes = self
            .plant_shapes
            .iter()
            .enumerate()
            .map(crate::plant::Shape::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let mut blocks = vec![air_def];
        let mut states = vec![BlockState::builder().block(0).build()];
        let mut by_name = HashMap::from([(air, 0)]);

        // Air emits nothing; every block appends one level per state.
        let mut emissions = vec![0];
        let mut light_shapes = LightShapePool::default();
        // Shared by every block so equal paints receive one palette index.
        let mut paints = PaintPalette::default();
        for (id, data) in self.data {
            let state_file = self.states.get(id).ok_or_else(|| {
                RegistryError::MissingBlockState {
                    block: id.to_string(),
                }
            })?;
            let block = Self::fit_u16(blocks.len())?;
            let first_state = BlockId(Self::fit_u16(states.len())?);
            let mut baker = BlockBaker::builder()
                .id(id)
                .data(data)
                .states(state_file)
                .plant_shapes(&plant_shapes)
                .block(block)
                .builder(&self)
                .paints(&mut paints)
                .build();
            let properties = baker.properties();
            // Large property products must reach the state-limit error even
            // when their exact size exceeds the platform's integer range.
            let count =
                properties.iter().fold(1usize, |product, (_, values)| {
                    product.saturating_mul(values.len().max(1))
                });
            // Append only authored, placeable species forms after the original generator states.
            let forms = baker.placement_forms()?;
            let count = count.saturating_add(forms.len());
            let total = states.len().saturating_add(count);
            if total > usize::from(u16::MAX) + 1 {
                return Err(RegistryError::TooManyStates { count: total });
            }
            // Opaque faces participate in baked occlusion and greedy merging at full height.
            if data.surface_drop > 15
                || (data.surface_drop > 0
                    && data.render_layer != Layer::Translucent)
            {
                return Err(RegistryError::BadSurfaceDrop {
                    block: id.to_string(),
                    drop: data.surface_drop,
                });
            }
            if data.view_medium == crate::ViewMedium::Water
                && data.render_layer != Layer::Translucent
            {
                return Err(RegistryError::BadWaterLayer {
                    block: id.to_string(),
                });
            }
            // Flow rules and fluid rendering read the vanilla sixteen levels by index.
            if data.fluid.is_some()
                && !data.properties.get("level").is_some_and(|values| {
                    values.len() == usize::from(crate::FluidLevel::VALUES)
                        && values
                            .iter()
                            .enumerate()
                            .all(|(level, value)| *value == level.to_string())
                })
            {
                return Err(RegistryError::BadFluidLevels {
                    block: id.to_string(),
                });
            }
            let def = BlockDef::builder()
                .hardness(data.hardness)
                .requires_tool(data.requires_tool)
                .drop(data.drop.clone())
                // Keep state selectors for the item pass, including forward references.
                .state_drops(data.state_drops.clone())
                .name(id.clone())
                .first_state(first_state)
                .state_count(Self::fit_u16(count)?)
                .properties(properties)
                .forms(forms)
                .cull_same(data.cull_same)
                .biome_blend(data.biome_tint.filter(|_| data.biome_blend))
                .view_medium(data.view_medium)
                .exposed_height(1.0 - f32::from(data.surface_drop) / 16.0)
                .flow_texture(baker.flow_texture()?)
                .light_color(baker.light_color()?)
                .build();
            states.extend(baker.bake_states(&def, &mut light_shapes)?);
            emissions.extend(baker.emissions(&def)?);
            blocks.push(def);
            by_name.insert(id.clone(), block);
        }

        let tags = TagTable::bake(
            TagExpander::builder()
                .files(self.tags)
                .by_name(&by_name)
                .build()
                .expand()?,
            &blocks,
            states.len(),
        );
        let mut registry = BlockRegistry::builder()
            .emissions(emissions.into_iter().collect())
            .blocks(blocks)
            .states(states)
            .plant_shapes(plant_shapes)
            .by_name(by_name)
            // Resolve once so waterfall contact queries only read the tag's state bitset.
            .ice(tags.tag(&Self::ICE_TAG.parse().expect("valid built-in ice tag")))
            .replaceable(tags.tag(&"horizon:replaceable".parse().expect("valid replacement tag")))
            .tags(tags)
            .paints(paints.into())
            .build();
        registry.install_behaviors(self.data)?;
        Ok(registry)
    }
}

/// Physics, targeting and opaque sides shared by a part's visual choices.
struct ModelGeometry {
    boxes: Vec<Aabb>,
    /// Finer picking boxes of a sliced model; ordinary element bounds suffice otherwise.
    sliced: Option<Vec<Aabb>>,
    surfaces: [Vec<SurfaceRect>; 6],
}

impl ModelGeometry {
    /// The boxes rays pick the model by.
    fn selection(&self) -> &[Aabb] {
        self.sliced.as_deref().unwrap_or(&self.boxes)
    }

    /// Element declaration order has no effect on collision or selection.
    fn equivalent(&self, other: &Self) -> bool {
        let same_boxes = |a: &[Aabb], b: &[Aabb]| {
            a.iter().all(|left| {
                b.iter().any(|right| {
                    left.min.abs_diff_eq(right.min, FaceQuad::EPSILON)
                        && left.max.abs_diff_eq(right.max, FaceQuad::EPSILON)
                })
            })
        };
        same_boxes(&self.boxes, &other.boxes)
            && same_boxes(&other.boxes, &self.boxes)
            && same_boxes(self.selection(), other.selection())
            && same_boxes(other.selection(), self.selection())
            && self
                .surfaces
                .iter()
                .zip(&other.surfaces)
                .all(|(left, right)| {
                    left.iter().all(|r| r.covered_by(right.iter()))
                        && right.iter().all(|r| r.covered_by(left.iter()))
                })
    }
}

/// Bakes all states of a single block.
#[derive(TypedBuilder)]
struct BlockBaker<'a> {
    id: &'a ResourceLocation,
    data: &'a BlockDataFile,
    states: &'a BlockStateFile,
    plant_shapes: &'a [crate::plant::Shape],
    block: u16,
    builder: &'a RegistryBuilder<'a>,
    /// Registry-wide paint palette filled while faces are baked.
    paints: &'a mut PaintPalette,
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

    /// Block light of every state in state order: the authored level, or by state the
    /// brightest key the state matches and zero when it matches none.
    fn emissions(&self, def: &BlockDef) -> Result<Vec<u8>, RegistryError> {
        let keyed = match &self.data.light_emission {
            LightEmission::Uniform(level) => vec![(BTreeMap::new(), *level)],
            LightEmission::ByState(levels) => levels
                .iter()
                .map(|(key, level)| Ok((self.parse_key(key)?, *level)))
                .collect::<Result<_, RegistryError>>()?,
        };
        if let Some((_, level)) =
            keyed.iter().find(|(_, level)| *level > BlockDef::MAX_LIGHT)
        {
            return Err(RegistryError::BadLightEmission {
                block: self.id.to_string(),
                level: *level,
            });
        }
        Ok((0..usize::from(def.state_count))
            .map(|offset| {
                let values: Vec<_> = def.state_values(offset).collect();
                keyed
                    .iter()
                    .filter(|(when, _)| {
                        when.iter().all(|(property, value)| {
                            values
                                .contains(&(property.as_str(), value.as_str()))
                        })
                    })
                    .map(|(_, level)| *level)
                    .max()
                    .unwrap_or(0)
            })
            .collect())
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

    /// The block's authored light color, checked to belong to a light source and to hold
    /// finite, non-negative channels.
    fn light_color(&self) -> Result<Option<Vec3>, RegistryError> {
        let Some(color) = self.data.light_color else {
            return Ok(None);
        };
        let valid = self.data.light_emission.any()
            && color.iter().all(|c| c.is_finite() && *c >= 0.0);
        if !valid {
            return Err(RegistryError::BadLightColor {
                block: self.id.to_string(),
            });
        }
        Ok(Some(Vec3::from_array(color)))
    }

    /// Fluid texture array location of the block's flowing-surface texture, if it names one.
    fn flow_texture(&self) -> Result<Option<TextureRef>, RegistryError> {
        let Some(texture) = self
            .data
            .fluid
            .as_ref()
            .and_then(|f| f.flow_texture.as_ref())
        else {
            return Ok(None);
        };
        // Headless fixtures build no fluid array and draw no flowing surfaces.
        let Some(table) = self.builder.fluid_textures else {
            return Ok(None);
        };
        table.get(texture).map(Some).ok_or_else(|| {
            RegistryError::MissingTexture {
                owner: self.id.to_string(),
                texture: texture.to_string(),
            }
        })
    }

    /// Bakes one visual candidate and its geometry before any per-state assembly.
    fn bake_model(
        &mut self,
        variant: &VariantModel,
    ) -> Result<(Vec<BakedFace>, ModelGeometry), RegistryError> {
        // Checked here so a missing top-level reference names the owning block.
        if !self.builder.models.contains_key(&variant.model) {
            return Err(RegistryError::MissingModel {
                referrer: self.id.to_string(),
                model: variant.model.to_string(),
            });
        }
        let model = ModelResolver {
            models: self.builder.models,
        }
        .resolve(&variant.model)?;
        let pose = Pose {
            rotate_x: self.quarter(variant.x)?,
            rotate_y: self.quarter(variant.y)?,
            uvlock: variant.uvlock,
        };
        let mut surfaces: [Vec<SurfaceRect>; 6] = Default::default();
        let mut faces = Vec::new();
        let mut boxes = Vec::with_capacity(model.elements.len());
        let slices = self.data.selection_slices();
        let mut sliced = slices.map(|_| Vec::new());
        for element in &model.elements {
            // Errors name the model that defines the element.
            let owner = model.source.as_ref().unwrap_or(&variant.model);
            let shape = ElementShape::new(element, pose, owner, self)?;
            let outline_sides = if slices.is_some() {
                element
                    .faces
                    .iter()
                    .fold(0u8, |sides, f| sides | (1 << f.side.index()))
            } else {
                0
            };
            for face in &element.faces {
                let (mut baked, hides) = shape.bake_face(face, self)?;
                if outline_sides != 0 {
                    baked.outline_edges =
                        face.side.outline_edges(outline_sides);
                }
                if let Some(side) = hides
                    && let Some(rect) =
                        SurfaceRect::from_quad(side, &baked.corners)
                    && let Some(side_surfaces) = surfaces.get_mut(side.index())
                {
                    side_surfaces.push(rect);
                }
                faces.push(baked);
            }
            boxes.push(shape.bounds(shape.cell));
            if let (Some(slices), Some(sliced)) = (slices, &mut sliced) {
                shape.append_selection(sliced, slices);
            }
        }
        Ok((
            faces,
            ModelGeometry {
                boxes,
                sliced,
                surfaces,
            },
        ))
    }
}

/// What baking a face needs from the owner of the model: texture slots, paints, and whether
/// its faces may hide a neighbour's.
trait FaceOwner {
    /// Id named in errors about the owner's faces.
    fn name(&self) -> &ResourceLocation;

    /// Texture array locations the owner's faces resolve against.
    fn textures(&self) -> &TextureTable;

    /// Texture array location of a resolved face's texture.
    ///
    /// # Errors
    /// [`RegistryError::MissingTexture`] when the array lacks it.
    fn texture(
        &self,
        texture: &ResourceLocation,
    ) -> Result<TextureRef, RegistryError> {
        self.textures().get(texture).ok_or_else(|| {
            RegistryError::MissingTexture {
                owner: self.name().to_string(),
                texture: texture.to_string(),
            }
        })
    }

    /// Palette index of the face's tint and lighting.
    ///
    /// # Errors
    /// Paints the owner cannot draw and a full palette.
    fn paint(
        &mut self,
        face: &ResolvedFace,
    ) -> Result<FacePaint, RegistryError>;

    /// Whether the owner's grid-aligned faces may hide the neighbouring cell's.
    fn hides_neighbours(&self) -> bool;

    /// Whether the owner accepts an element turned by `rotation`.
    fn accepts(&self, rotation: &RotationFile) -> bool;
}

impl FaceOwner for BlockBaker<'_> {
    fn name(&self) -> &ResourceLocation {
        self.id
    }

    fn textures(&self) -> &TextureTable {
        self.builder.textures
    }

    fn paint(
        &mut self,
        face: &ResolvedFace,
    ) -> Result<FacePaint, RegistryError> {
        let tint = face
            .tint
            .and_then(|index| self.data.tints.get(index))
            .copied()
            .unwrap_or([255; 3]);
        self.paints.intern(crate::Paint {
            tint,
            shade: face.shade,
            // Foliage slot one is the fixed snow cap, independent of the local leaf colour.
            biome: match (face.tint, self.data.biome_tint) {
                (None, _) | (Some(1), Some(crate::BiomeTint::Foliage)) => None,
                (_, role) => role,
            },
        })
    }

    fn hides_neighbours(&self) -> bool {
        self.data.render_layer == Layer::Opaque
    }

    /// Block elements sit in the world grid, so they keep MC's five angles.
    fn accepts(&self, rotation: &RotationFile) -> bool {
        rotation.is_valid()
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
    /// Prepares `element` of `model` for baking under `pose`, when `owner` accepts its
    /// rotation.
    fn new(
        element: &'a ResolvedElement,
        pose: Pose,
        model: &ResourceLocation,
        owner: &impl FaceOwner,
    ) -> Result<Self, RegistryError> {
        if let Some(rotation) = &element.rotation
            && !owner.accepts(rotation)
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

    /// Bakes one face and identifies its potential contribution to an opaque cell boundary.
    fn bake_face(
        &self,
        face: &ResolvedFace,
        owner: &mut impl FaceOwner,
    ) -> Result<(BakedFace, Option<Face>), RegistryError> {
        let quad = FaceQuad::new(face.side, &self.cell);
        let corners = quad.corners.map(|c| self.place(c));
        let texture = owner.texture(&face.texture)?;
        let turned = face.side.rotated(self.pose.rotate_x, self.pose.rotate_y);
        let uvs = self.pose.texture_coordinates(face, turned, owner.name())?;
        let paint = owner.paint(face)?;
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
        let tile = if aligned
            && quad.full
            && face.covers_texture()
            && let Some(start) =
                uvs.iter().position(|uv| *uv == TileKey::UVS[0])
        {
            // A tile starts at texture bottom-left, even after UV rotation.
            let mut oriented = corners;
            oriented.rotate_left(start);
            let mut tile = TileKey::new(turned, &oriented, texture.base_layer);
            tile.paint = paint;
            Some(tile)
        } else {
            None
        };
        let hides = (owner.hides_neighbours() && aligned).then_some(turned);
        let baked = BakedFace::builder()
            .corners(corners)
            .uvs(uvs)
            .normal(normal)
            .cull(cull)
            .boundary(aligned.then_some(turned))
            .ao_face((aligned && face.ambient_occlusion).then_some(turned))
            .paint(paint)
            .texture(texture)
            .tile(tile)
            .build();
        Ok((baked, hides))
    }

    /// Bounds a rotated element in slices so long narrow shapes remain targetable along
    /// their length. Axis-aligned elements already have exact bounds.
    fn append_selection(&self, boxes: &mut Vec<Aabb>, slices: u8) {
        let mut cell = self.cell;
        if let Some(rotation) = self.rotation {
            let size = cell.max - cell.min;
            let axis =
                (size * (Vec3::ONE - rotation.axis.unit())).max_position();
            for index in 1..slices {
                let fraction = f32::from(index) / f32::from(slices);
                cell.max[axis] = self.cell.min[axis] + size[axis] * fraction;
                boxes.push(self.bounds(cell));
                cell.min[axis] = cell.max[axis];
            }
            cell.max[axis] = self.cell.max[axis];
        }
        boxes.push(self.bounds(cell));
    }

    /// Axis-aligned bounds of a local box after element and blockstate rotation.
    fn bounds(&self, cell: Aabb) -> Aabb {
        let (min, max) = (cell.min, cell.max);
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

/// Right-angle rotation applied to a model around the cell centre; the default leaves it
/// unturned.
#[derive(Clone, Copy, Default)]
struct Pose {
    rotate_x: Quarter,
    rotate_y: Quarter,
    uvlock: bool,
}

impl Pose {
    /// Rotate the authored rectangle, preserving the repeat phase within the packed UV range.
    fn texture_coordinates(
        self,
        face: &ResolvedFace,
        turned: Face,
        block: &ResourceLocation,
    ) -> Result<[Vec2; 4], RegistryError> {
        let [u1, v1, u2, v2] = face.uv.map(|v| v / 16.0);
        let mut uvs = [
            Vec2::new(u1, v2),
            Vec2::new(u2, v2),
            Vec2::new(u2, v1),
            Vec2::new(u1, v1),
        ];
        uvs.rotate_left(usize::from(face.rotation.steps()));
        if self.uvlock {
            self.lock_uvs(face.side, turned, &mut uvs);
        }
        // A common whole-tile shift preserves interpolation, including reversed and rotated UVs.
        // Leave representable coordinates untouched so existing authored UVs remain observable.
        let min = uvs.into_iter().fold(Vec2::splat(f32::INFINITY), Vec2::min);
        let max = uvs
            .into_iter()
            .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
        let limit = crate::TextureRef::MAX_UV_STEP as f32;
        let scale = crate::TextureRef::UV_SCALE;
        let shift = Vec2::select(
            min.cmplt(Vec2::ZERO)
                | (max * scale).round().cmpgt(Vec2::splat(limit)),
            min.floor(),
            Vec2::ZERO,
        );
        if !min.is_finite()
            || !max.is_finite()
            || ((max - shift) * scale).round().max_element() > limit
        {
            return Err(RegistryError::UvRange {
                block: block.to_string(),
                side: face.side,
                uv: format!("{:?}", face.uv),
            });
        }
        for uv in &mut uvs {
            *uv -= shift;
        }
        Ok(uvs)
    }

    /// Keeps UVs in the destination face basis when the blockstate rotates.
    fn lock_uvs(self, source: Face, dest: Face, uvs: &mut [Vec2; 4]) {
        // The transformed unit bottom-left corner identifies the in-plane
        // quarter turn. Rotate about the texture centre so subrectangles
        // retain their world-space anchor as well as their orientation.
        let start = self.apply(FaceQuad::new(source, &Aabb::FULL).corners[0]);
        let basis = FaceQuad::new(dest, &Aabb::FULL);
        let turns = basis.corners.iter().position(|p| *p == start).unwrap_or(0);
        for uv in uvs {
            let Vec2 { x, y } = *uv;
            *uv = match turns {
                1 => Vec2::new(y, 1.0 - x),
                2 => Vec2::new(1.0 - x, 1.0 - y),
                3 => Vec2::new(1.0 - y, x),
                _ => *uv,
            };
        }
    }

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
    const EPSILON: f32 = SurfaceRect::EPSILON;

    /// Builds the quad of `face` on box `b` (cell units).
    ///
    /// Each face has a viewer "right" vector `r` and "up" vector `u` so
    /// that `r × u` is the outward normal; corners are bottom-left,
    /// bottom-right, top-right, top-left as seen from outside.
    fn new(face: Face, b: &Aabb) -> FaceQuad {
        let (r, u) = face.basis();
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

    use glam::{IVec3, Vec3};

    use super::*;
    use crate::{
        Aabb, BakedFace, BlockId, Face, FromJson, Layer, SupportType,
        TextureRef, TextureTable, TileKey,
    };

    /// A full cube with outward cullfaces and a shared texture.
    const CUBE_ALL: &str = r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
                "up":{"texture":"#all","cullface":"up"},
                "down":{"texture":"#all","cullface":"down"},
                "north":{"texture":"#all","cullface":"north"},
                "south":{"texture":"#all","cullface":"south"},
                "east":{"texture":"#all","cullface":"east"},
                "west":{"texture":"#all","cullface":"west"}}}]}"##;

    /// Base models shared by the tests, as MC JSON.
    const MODELS: &[(&str, &str)] = &[
        ("block/cube_all", CUBE_ALL),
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
                .plant_shapes(&[[1, 0, 1, 10, 8, 10]; 15])
                .states(&self.states)
                .data(&self.data)
                .models(&self.models)
                .textures(&texture_table())
                .tags(&BTreeMap::new())
                .build()
                .build()
        }
    }

    /// A misspelled plant ID must fail loading instead of silently drawing its icon in terrain.
    #[test]
    fn plant_ranges_are_validated_when_baking() {
        let data = r#"{"solid":false,"render_layer":"cutout","properties":{"source_sprite":["Iris"]}}"#;
        let states = r#"{"variants":{"":{"model":"block/log"}},
            "plants":{"Iris":{"normal":{"first":12,"count":3,"wind":1}}}}"#;
        Fixture::new()
            .block("flora", states, data)
            .build()
            .expect("valid plant variant range");
        for bad in [
            states.replace("Iris", "Iirs"),
            states.replace("12", "13"),
            states.replace("12", "65535"),
            states.replace("wind\":1", "wind\":21"),
        ] {
            assert!(
                Fixture::new().block("flora", &bad, data).build().is_err(),
                "{bad}"
            );
        }
    }

    impl BlockState {
        /// Borrows the one contiguous group expected by fixed-model fixtures.
        fn single_face_group(&self) -> &[BakedFace] {
            let mut group = None;
            self.for_each_face_group(IVec3::ZERO, |faces| {
                assert!(
                    group.replace(faces).is_none(),
                    "expected a single face group"
                );
            });
            group.expect("fixed models visit one group, including air")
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
        assert!(r.state(BlockId::AIR).single_face_group().is_empty());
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

    /// A property product beyond the platform integer range reports the registry limit.
    #[test]
    fn overflowing_property_product_reports_too_many_states() {
        let mut fixture = Fixture::new().cube("stone", "stone", "opaque");
        let data = fixture.data.values_mut().next().unwrap();
        for index in 0..usize::BITS {
            data.properties.insert(
                format!("switch_{index}"),
                vec!["off".into(), "on".into()],
            );
        }
        assert!(matches!(
            fixture.build(),
            Err(RegistryError::TooManyStates { .. })
        ));
    }

    /// Every face of a full cube is mergeable and decodes to itself.
    #[test]
    fn full_cube_faces_carry_tile_keys() {
        let r = Fixture::new()
            .cube("stone", "stone", "opaque")
            .build()
            .unwrap();
        let s = state(&r, "stone");
        assert_eq!(s.single_face_group().len(), 6);
        assert!(s.single_face_group().iter().all(|f| f.tile.is_some_and(
            |t| {
                Some(t.side) == f.ao_face
                    && t.layer == f.texture.base_layer
                    && t.corners() == f.corners
                    && f.uvs == TileKey::UVS
            }
        )));
    }

    /// Invalid behavior references fail at registration with the owning block and property.
    #[test]
    fn invalid_behaviors_report_the_declared_block() {
        for (props, solid, behavior, expected) in [
            ("{}", true, r#"{"look_facing":"direction"}"#, "direction"),
            (
                r#"{"open":["true","ajar"]}"#,
                true,
                r#"{"toggle":"open"}"#,
                "open",
            ),
            (
                "{}",
                true,
                r#"{"connects_to":"unknown"}"#,
                "horizon:unknown",
            ),
            ("{}", true, r#"{"furnace":"lit"}"#, "lit"),
            ("{}", true, r#"{"collision":"gate"}"#, "Gate collision"),
            ("{}", true, r#"{"collision":"fence"}"#, "Fence collision"),
            // Chaining must never silently grant a ground plant overhead support.
            (
                r#"{"source_sprite":["Grass","Vine"]}"#,
                false,
                r#"{"needs_support":true,"ceiling_sprites":["Vine"],"chain_sprites":["Grass"]}"#,
                "chain sprite Grass",
            ),
            (
                r#"{"open":["true","false"],"facing":["east","south","north","west"]}"#,
                false,
                r#"{"look_facing":"facing","toggle":"open","collision":"gate"}"#,
                "Gate collision",
            ),
        ] {
            let data = format!(
                r#"{{"properties":{props},"solid":{solid},"render_layer":"opaque","behaviors":{behavior}}}"#
            );
            let err = Fixture::new()
                .simple(
                    "panel",
                    "block/cube_all",
                    r#"{"all":"block/stone"}"#,
                    &data,
                )
                .build()
                .unwrap_err();
            assert!(matches!(err, RegistryError::BadBehavior { block, reason }
                if block == "horizon:panel" && reason.contains(expected)));
        }
    }

    /// A child can enable AO again and an unconfigured tint slot retains the texture color.
    #[test]
    fn child_ao_override_and_missing_tint_keep_independent_defaults() {
        let r = Fixture::new()
            .model("block/dark", r#"{"ambientocclusion":false,"elements":[{"from":[0,0,0],"to":[16,16,16],
                "shade":false,"faces":{"up":{"texture":"block/stone","tintindex":2}}}]}"#)
            .model("block/bright", r#"{"parent":"block/dark","ambientocclusion":true}"#)
            .simple("panel","block/bright","{}",r#"{"solid":true,"render_layer":"opaque","tints":[[1,2,3]]}"#)
            .build().unwrap();
        let face = &state(&r, "panel").single_face_group()[0];
        assert_eq!(face.ao_face, Some(Face::Up));
        assert_eq!(r.paint(face.paint).tint, [255; 3]);
        assert!(!r.paint(face.paint).shade);
    }

    /// A block's biome tint reaches only its tinted faces, which keep the fixed tint for items.
    #[test]
    fn biome_tint_follows_tinted_faces_only() {
        let r = Fixture::new().model("block/turf_base", r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
            "faces":{"up":{"texture":"block/stone","tintindex":0},"down":{"texture":"block/stone"}}}]}"#)
            .simple("turf", "block/turf_base", "{}", r#"{"solid":true,"render_layer":"opaque","tints":[[9,8,7]],"biome_tint":"grass"}"#)
            .build().unwrap();
        let paints: Vec<_> = state(&r, "turf")
            .single_face_group()
            .iter()
            .map(|face| r.paint(face.paint))
            .map(|paint| (paint.tint, paint.biome))
            .collect();
        assert!(paints.contains(&([9, 8, 7], Some(crate::BiomeTint::Grass))));
        assert!(paints.contains(&([255; 3], None)));
    }

    /// A rotated, tinted face keeps identical UVs and paint after greedy merging.
    #[test]
    fn face_rotation_tint_and_lighting_survive_baking() {
        let r = Fixture::new().model("block/panel_base", r#"{"ambientocclusion":false,
            "elements":[{"from":[0,0,0],"to":[16,16,16],"shade":false,
            "faces":{"up":{"texture":"block/stone","rotation":90,"tintindex":0}}}]}"#)
            .simple("panel", "block/panel_base", "{}", r#"{"solid":true,"render_layer":"opaque","tints":[[128,64,32]]}"#)
            .build().unwrap();
        let face = &state(&r, "panel").single_face_group()[0];
        assert!(face.ao_face.is_none());
        assert_eq!(r.paint(face.paint).tint, [128, 64, 32]);
        assert!(!r.paint(face.paint).shade);
        let tile = face.tile.unwrap();
        assert_eq!(tile.paint, face.paint);
        for (corner, uv) in tile.corners().into_iter().zip(TileKey::UVS) {
            let i = face.corners.iter().position(|p| *p == corner).unwrap();
            assert_eq!(face.uvs[i], uv);
        }
        assert_eq!(face.uvs[0], TileKey::UVS[1]);
        assert!(state(&r, "panel").occludes[Face::Up.index()]);
    }

    /// Tinted faces point at their own registry palette entry; index zero stays the default paint.
    #[test]
    fn baked_faces_carry_palette_indices() {
        let r = Fixture::new().model("block/panel_base", r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
            "faces":{"up":{"texture":"block/stone","tintindex":0}}}]}"#)
            .simple("panel", "block/panel_base", "{}", r#"{"solid":true,"render_layer":"opaque","tints":[[128,64,32]]}"#)
            .build().unwrap();
        let paint = state(&r, "panel").single_face_group()[0].paint;
        assert_ne!(paint.index(), 0);
        assert_eq!(r.paint(paint).tint, [128, 64, 32]);
        assert_eq!(r.paints()[0], crate::Paint::default());
    }

    /// A shared integer translation preserves the repeat phase and gradient of every corner.
    #[test]
    fn repeated_uvs_fit_as_one_rectangle_or_fail_during_baking() {
        let bake = |uv: &str| {
            Fixture::new()
                .model("block/span", &format!(r#"{{"elements":[{{"from":[0,0,0],"to":[16,16,16],
                    "faces":{{"up":{{"texture":"block/stone","uv":{uv},"rotation":90}}}}}}]}}"#))
                .simple("panel","block/span","{}",r#"{"solid":true,"render_layer":"opaque"}"#)
                .build()
        };
        let registry = bake("[-4,1032,12,1048]").unwrap();
        let face = &state(&registry, "panel").single_face_group()[0];
        assert_eq!(
            face.uvs.map(|uv| uv.to_array()),
            [[1.75, 1.5], [1.75, 0.5], [0.75, 0.5], [0.75, 1.5]]
        );
        assert!(matches!(
            bake("[0,0,1024,16]"),
            Err(RegistryError::UvRange { .. })
        ));
    }

    /// Even a small authored crop must keep its rotated sampling rectangle on a full face.
    #[test]
    fn near_full_uv_keeps_the_rotated_crop_out_of_the_greedy_mask() {
        let registry = Fixture::new()
            .model("block/panel_base", r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
                "faces":{"up":{"texture":"block/stone","uv":[0.00005,0,16,16],"rotation":90}}}]}"#)
            .simple("panel","block/panel_base","{}",r#"{"solid":true,"render_layer":"opaque"}"#)
            .build().unwrap();
        let face = &state(&registry, "panel").single_face_group()[0];
        assert_eq!(face.uvs[3], Vec2::new(0.00005 / 16., 1.));
        assert!(
            face.tile.is_none(),
            "a greedy tile would discard the UV crop"
        );
    }

    /// UV lock rotates subrectangles about the texture centre while retaining the face turn.
    #[test]
    fn locked_subrectangle_respects_face_rotation() {
        let r = Fixture::new()
            .model("block/turn", r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
                "up":{"texture":"block/stone","uv":[2,4,6,12],"rotation":90}}}]}"#)
            .block("turn", r#"{"variants":{"":{"model":"block/turn","y":90,"uvlock":true}}}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#).build().unwrap();
        let face = &state(&r, "turn").single_face_group()[0];
        assert_eq!(
            face.uvs.map(|p| (p * 16.0).to_array()),
            [[4., 6.], [12., 6.], [12., 2.], [4., 2.]]
        );
        assert!(face.tile.is_none());
    }

    /// For every face and right-angle pose, UV lock gives the destination face's canonical basis.
    #[test]
    fn locked_tiles_use_world_axes_after_combined_turns() {
        for x in [0, 90, 180, 270] {
            for y in [0, 90, 180, 270] {
                let r = Fixture::new().model("block/turn",r#"{"parent":"block/cube_all","textures":{"all":"block/stone"}}"#)
                    .block("turn",&format!(r#"{{"variants":{{"":{{"model":"block/turn","x":{x},"y":{y},"uvlock":true}}}}}}"#),
                        r#"{"solid":true,"render_layer":"opaque"}"#).build().unwrap();
                for face in state(&r, "turn").single_face_group() {
                    let side = face.cull.unwrap();
                    assert_eq!(
                        face.tile.unwrap().corners(),
                        FaceQuad::new(side, &Aabb::FULL).corners
                    );
                }
            }
        }
    }

    /// Invalid face parameters report the defining model even when the block inherits it.
    #[test]
    fn rejects_bad_model_face_fields() {
        for (field, value) in [("rotation", 45), ("tintindex", -2)] {
            let result = Fixture::new()
                .model("block/base",&format!(r#"{{"elements":[{{"from":[0,0,0],"to":[16,16,16],"faces":{{"up":{{"texture":"block/stone","{field}":{value}}}}}}}]}}"#))
                .simple("child","block/base","{}",r#"{"solid":true,"render_layer":"opaque"}"#)
                .build();
            assert!(
                matches!(result, Err(RegistryError::BadFace{model, field:f, value:v, ..}) if model=="horizon:block/base" && field==f && value==v)
            );
        }
    }

    /// Rotated faces keep exact corners and differ in orientation.
    #[test]
    fn rotated_log_tiles_decode_to_baked_corners() {
        let r = Fixture::new().log().build().unwrap();
        let log = r.default_state(r.block_by_name("log").unwrap());
        let y = r.state(log).single_face_group();
        let x = r
            .state(r.with_property(log, "axis", "x").unwrap())
            .single_face_group();
        for f in y.iter().chain(x) {
            assert_eq!(f.tile.map(TileKey::corners), Some(f.corners));
        }
        // Same side, different rotation: different key.
        let up = |fs: &[BakedFace]| {
            fs.iter()
                .find(|f| f.cull == Some(Face::Up))
                .and_then(|f| f.tile)
        };
        assert_ne!(up(y).map(|t| t.orientation), up(x).map(|t| t.orientation));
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
        for f in state(&r, "slab").single_face_group() {
            let full_bottom = f.normal == Vec3::NEG_Y;
            assert_eq!(f.tile.is_some(), full_bottom, "{:?}", f.normal);
        }
        assert!(
            state(&r, "plant")
                .single_face_group()
                .iter()
                .all(|f| f.tile.is_none())
        );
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
        let up = state(&r, "odd")
            .single_face_group()
            .iter()
            .find(|f| f.normal == Vec3::Y);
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
            .single_face_group()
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
            "`horizon:grass`: texture `horizon:block/grass_top` not found"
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

    /// A present multipart member conflicts with variants even when its value is null.
    #[test]
    fn explicit_null_multipart_is_validated_as_a_declared_section() {
        let data = r#"{"solid":true,"render_layer":"opaque"}"#;
        let conflict = Fixture::new()
            .block(
                "m",
                r#"{"variants":{"":{"model":"block/log"}},"multipart":null}"#,
                data,
            )
            .build()
            .unwrap_err()
            .to_string();
        assert!(
            conflict.contains("both variants and multipart"),
            "{conflict}"
        );
        let invalid = Fixture::new()
            .block("m", r#"{"multipart":null}"#, data)
            .build()
            .unwrap_err()
            .to_string();
        assert!(
            invalid.contains("multipart") && invalid.contains("array"),
            "{invalid}"
        );
    }

    /// Nested conditions combine multiple properties and append matching parts in file order.
    #[test]
    fn multipart_conditions_compose_faces_and_physical_shapes() {
        let states = r#"{"multipart":[
          {"apply":{"model":"post"}},
          {"when":{"OR":[{"axis":"x|z"},{"AND":[{"axis":"y"},{"open":"true"}]}]},
           "apply":{"model":"arm"}}
        ]}"#;
        let r = Fixture::new()
            .model("post", r#"{"elements":[{"from":[6,0,6],"to":[10,16,10],"faces":{"up":{"texture":"block/dirt"}}}]}"#)
            .model("arm", r#"{"elements":[{"from":[0,4,7],"to":[6,6,9],"faces":{"up":{"texture":"block/stone"}}}]}"#)
            .block("m", states, r#"{"properties":{"axis":["y","x","z"],"open":["false","true"]},"solid":true,"render_layer":"opaque"}"#)
            .build().unwrap();
        let base = r.default_state(r.block_by_name("m").unwrap());
        for (axis, open, count) in [
            ("y", "false", 1),
            ("y", "true", 2),
            ("x", "false", 2),
            ("z", "false", 2),
        ] {
            let id = r.with_property(base, "axis", axis).unwrap();
            let state = r.state(r.with_property(id, "open", open).unwrap());
            assert_eq!(state.collision.len(), count);
            assert_eq!(state.selection, state.collision);
            assert_eq!(state.single_face_group().len(), count);
            assert_eq!(state.single_face_group()[0].texture, tex("dirt"));
            if count == 2 {
                assert_eq!(state.single_face_group()[1].texture, tex("stone"));
                assert_eq!(
                    state.selection[1].min,
                    Vec3::new(0., 0.25, 7. / 16.)
                );
            }
        }
    }

    /// Complementary partial surfaces occlude a whole side, while duplicate halves leave a gap.
    #[test]
    fn multipart_occlusion_requires_complete_surface_coverage() {
        let r = Fixture::new()
            .model("half", r#"{"elements":[{"from":[0,0,0],"to":[8,16,16],"faces":{"up":{"texture":"block/stone"}}}]}"#)
            .block("m", r#"{"multipart":[{"apply":{"model":"half"}},{"apply":{"model":"half"}},{"when":{"whole":"true"},"apply":{"model":"half","y":180}}]}"#,
                r#"{"properties":{"whole":["false","true"]},"solid":true,"render_layer":"opaque"}"#)
            .build().unwrap();
        let id = r.default_state(r.block_by_name("m").unwrap());
        assert!(!r.state(id).occludes[Face::Up.index()]);
        let whole = r.with_property(id, "whole", "true").unwrap();
        assert!(r.state(whole).occludes[Face::Up.index()]);
        assert!(!r.state(whole).occludes[Face::Down.index()]);
    }

    /// Editing a partial face preserves light paths across reordered, split, or duplicated model elements.
    #[test]
    fn equivalent_partial_faces_share_light_shape() {
        let model = |panels: &[[u8; 4]]| {
            let elements = panels.iter().map(|[x0, x1, z0, z1]| format!(
                r#"{{"from":[{x0},14,{z0}],"to":[{x1},16,{z1}],"faces":{{"up":{{"texture":"block/stone"}}}}}}"#
            )).collect::<Vec<_>>().join(",");
            format!(r#"{{"elements":[{elements}]}}"#)
        };
        let mut fixture = Fixture::new();
        for (name, pieces) in [
            ("original", &[[0, 6, 0, 8], [10, 16, 0, 8]][..]),
            ("reordered", &[[10, 16, 0, 8], [0, 6, 0, 8]]),
            (
                "split",
                &[
                    [10, 16, 0, 4],
                    [10, 16, 3, 8],
                    [3, 6, 0, 8],
                    [0, 3, 0, 8],
                    [0, 3, 0, 8],
                ],
            ),
            ("different", &[[0, 4, 0, 8], [8, 16, 0, 8]]),
        ] {
            fixture = fixture
                .model(&format!("block/{name}"), &model(pieces))
                .block(
                    name,
                    &format!(
                        r#"{{"variants":{{"":{{"model":"block/{name}"}}}}}}"#
                    ),
                    r#"{"solid":true,"render_layer":"opaque"}"#,
                );
        }
        let registry = fixture.build().unwrap();
        let original = state(&registry, "original");
        for name in ["reordered", "split"] {
            let equivalent = state(&registry, name);
            assert!(original.same_light_shape(equivalent), "{name}");
            assert!(std::sync::Arc::ptr_eq(
                original.partial_sides.as_ref().unwrap(),
                equivalent.partial_sides.as_ref().unwrap()
            ));
        }
        assert!(!original.same_light_shape(state(&registry, "different")));
    }

    /// Each malformed rule reports its location even when its condition would never match.
    #[test]
    fn malformed_state_model_rules_name_block_and_location() {
        let data = r#"{"properties":{"axis":["y","x"]},"solid":true,"render_layer":"opaque"}"#;
        for (states, location) in [
            (r#"{"variants":{},"multipart":[]}"#, "multipart"),
            (r#"{"variants":{"axis=x":[]}}"#, "axis=x"),
            (
                r#"{"variants":{"axis=x":[{"model":"block/log","weight":0}]}}"#,
                "axis=x",
            ),
            (
                r#"{"variants":{"axis=x":[{"model":"block/log","weight":-1}]}}"#,
                "axis=x",
            ),
            (
                r#"{"variants":{"axis=x":[{"model":"block/log","weight":4294967295},{"model":"block/log"}]}}"#,
                "axis=x",
            ),
            (r#"{"multipart":[{"apply":[]}]}"#, "multipart[0]"),
            (
                r#"{"multipart":[{"when":{},"apply":{"model":"block/log"}}]}"#,
                "multipart[0]",
            ),
            (
                r#"{"multipart":[{"when":{"OR":[]},"apply":{"model":"block/log"}}]}"#,
                "multipart[0]",
            ),
            (
                r#"{"multipart":[{"when":{"axis":"x|"},"apply":{"model":"block/log"}}]}"#,
                "multipart[0]",
            ),
            (
                r#"{"multipart":[{"when":{"axis":"z"},"apply":{"model":"block/log"}}]}"#,
                "multipart[0]",
            ),
            (
                r#"{"multipart":[{"when":{"power":"on"},"apply":{"model":"block/log"}}]}"#,
                "multipart[0]",
            ),
            (r#"{"multipart":[{"when":{"axis":"x"}}]}"#, "multipart[0]"),
        ] {
            let error = Fixture::new()
                .block("m", states, data)
                .build()
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("horizon:m") && error.contains(location),
                "{states}: {error}"
            );
        }
    }

    /// Fixed states draw one contiguous slice and weighted states draw each matched part in order.
    #[test]
    fn fixed_and_weighted_states_visit_all_selected_faces() {
        let r = Fixture::new()
            .cube("stone", "stone", "opaque")
            .cube("dirt", "dirt", "opaque")
            .block("mixed", r#"{"multipart":[
                {"apply":{"model":"block/stone"}},
                {"apply":[{"model":"block/dirt"},{"model":"block/dirt","y":90}]}]}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#)
            .build().unwrap();
        for (name, expected) in [
            ("stone", vec![vec![tex("stone"); 6]]),
            ("mixed", vec![vec![tex("stone"); 6], vec![tex("dirt"); 6]]),
        ] {
            let mut groups = Vec::new();
            state(&r, name).for_each_face_group(IVec3::ZERO, |faces| {
                groups.push(
                    faces.iter().map(|face| face.texture).collect::<Vec<_>>(),
                );
            });
            assert_eq!(groups, expected, "{name}");
        }
    }

    /// Visually distinct candidates may share physical geometry, including rotated full cubes.
    #[test]
    fn weighted_candidates_must_agree_on_bounds_and_occlusion() {
        let f = Fixture::new()
            .model("top", r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"block/dirt"}}}]}"#)
            .model("half", r#"{"elements":[{"from":[0,0,0],"to":[16,8,16],"faces":{"up":{"texture":"block/dirt"}}}]}"#);
        for (model, valid) in
            [("block/log", true), ("top", false), ("half", false)]
        {
            let states = format!(
                r#"{{"variants":{{"":[{{"model":"block/log","weight":4}},{{"model":"{model}","y":90}}]}}}}"#
            );
            let built = Fixture {
                models: f.models.clone(),
                ..Fixture::default()
            }
            .block("m", &states, r#"{"solid":true,"render_layer":"opaque"}"#)
            .build();
            if valid {
                let r = built.unwrap();
                assert_eq!(state(&r, "m").selection, [Aabb::FULL]);
                assert!(state(&r, "m").is_full_occluder());
            } else {
                let error = built.unwrap_err().to_string();
                assert!(
                    error.contains("horizon:m") && error.contains("candidate"),
                    "{error}"
                );
            }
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

    /// Slicing a tilted rail tightens picking without changing its surface or torch support.
    #[test]
    fn rotated_selection_slices_follow_the_rail() {
        let registry = Fixture::new()
            .model(
                "block/rail",
                r#"{"elements":[{"from":[7,0,2],"to":[9,16,14],
                "rotation":{"origin":[8,0,8],"axis":"y","angle":45},
                "faces":{"up":{"texture":"block/stone"}}}]}"#,
            )
            .block(
                "rail",
                r#"{"variants":{"":{"model":"block/rail"}}}"#,
                r#"{"solid":true,"render_layer":"opaque","selection_slices":4}"#,
            )
            .build()
            .unwrap();
        let rail = state(&registry, "rail");
        assert_eq!(rail.single_face_group().len(), 1);
        assert_eq!(rail.selection.len(), 4);
        assert!(rail.is_face_sturdy(Face::Up, SupportType::Center));
        assert_eq!(rail.collision.len(), 1);
        let contains = |x, z| {
            let point = Vec3::new(x, 1., z) / 16.;
            rail.selection
                .iter()
                .any(|b| point.cmpge(b.min).all() && point.cmple(b.max).all())
        };
        // The centreline stays targetable from tip to tip, excluding the empty corners.
        for d in [4., 6., 8., 10., 12.] {
            assert!(contains(d, d));
        }
        assert!(!contains(4., 12.));
        assert!(!contains(12., 4.));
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
        assert_eq!(s.single_face_group().len(), 4);
        let near = |v: f32, targets: &[f32]| {
            targets.iter().any(|t| (v - t).abs() < 1e-5)
        };
        for f in s.single_face_group() {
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
        let face = &state(&r, "q").single_face_group()[0];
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
        let east = s
            .single_face_group()
            .iter()
            .find(|f| f.cull == Some(Face::East));
        assert_eq!(east.map(|f| f.texture), Some(tex("trunk_top")));
        let up = s
            .single_face_group()
            .iter()
            .find(|f| f.cull == Some(Face::Up));
        assert_eq!(up.map(|f| f.texture), Some(tex("trunk_side")));
        // Rotated faces keep their normal and AO side consistent.
        assert!(s.single_face_group().iter().all(|f| {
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
            .single_face_group()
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
            for f in r.state(id).single_face_group() {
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
                r#"{"solid":false,"render_layer":"translucent","cull_same":true,"surface_drop":4}"#)
            .build()
            .unwrap();
        let id = r.default_state(r.block_by_name("water").unwrap());
        assert!(r.state(id).collision.is_empty());
        assert_eq!(r.state(id).selection, vec![Aabb::FULL]);
        assert!(r.block_of(id).cull_same);
        assert!((r.block_of(id).exposed_height - 0.75).abs() < f32::EPSILON);
    }

    /// A content pack can emit light from any model within the four-bit propagation range.
    #[test]
    fn light_emission_validates_its_authored_range() {
        for emission in [0, 7, 15, 16, 255] {
            let data = format!(
                r#"{{"solid":true,"render_layer":"opaque","light_emission":{emission}}}"#
            );
            let result = Fixture::new()
                .simple(
                    "test_lamp",
                    "block/cube_all",
                    r#"{"all":"block/stone"}"#,
                    &data,
                )
                .build();
            if emission <= 15 {
                let registry = result.unwrap();
                assert_eq!(registry.max_light_emission(), emission);
                let lamp = registry.default_state(
                    registry.block_by_name("test_lamp").unwrap(),
                );
                assert_eq!(registry.emissions().level(lamp), emission);
            } else {
                let message = result.unwrap_err().to_string();
                assert!(
                    message.contains("horizon:test_lamp")
                        && message.contains("light_emission"),
                    "{message}"
                );
            }
        }
    }

    /// A light source's authored color reaches the registry; blocks without one take the
    /// warm default, and a color on a block that emits no light is an authoring error.
    #[test]
    fn light_color_parses_and_defaults() {
        let registry = Fixture::new()
            .simple(
                "test_torch",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque","light_emission":14,"light_color":[1.0,0.55,0.25]}"#,
            )
            .simple(
                "test_lamp",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque","light_emission":15}"#,
            )
            .build()
            .unwrap();
        let state = |name: &str| {
            registry.default_state(registry.block_by_name(name).unwrap())
        };
        assert_eq!(
            registry.light_color(state("test_torch")),
            Vec3::new(1.0, 0.55, 0.25)
        );
        assert_eq!(
            registry.light_color(state("test_lamp")),
            BlockRegistry::DEFAULT_LIGHT_COLOR
        );
        let message = Fixture::new()
            .simple(
                "test_dark",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque","light_color":[1.0,0.0,0.0]}"#,
            )
            .build()
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("horizon:test_dark")
                && message.contains("light_color"),
            "{message}"
        );
    }

    /// A furnace lights up only in its lit states, and its lit property switches by name.
    #[test]
    fn furnace_emits_light_only_while_lit() {
        let r = Fixture::new()
            .simple(
                "furnace",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"properties":{"facing":["north","east"],"lit":["false","true"]},
                    "solid":true,"render_layer":"opaque",
                    "light_emission":{"lit=true":13},"behaviors":{"furnace":"lit"}}"#,
            )
            .build()
            .unwrap();
        let off = r.default_state(r.block_by_name("furnace").unwrap());
        let east = r.with_property(off, "facing", "east").unwrap();
        let on = r.furnace_lit(east, true).unwrap();
        assert!(r.is_furnace(on) && !r.is_furnace(BlockId::AIR));
        assert_eq!(r.property(on, "facing"), Some("east"));
        assert_eq!(r.furnace_lit(on, false), Some(east));
        assert_eq!(
            (r.emissions().level(east), r.emissions().level(on)),
            (0, 13)
        );
        assert_eq!(r.max_light_emission(), 13);
        let err = Fixture::new()
            .simple(
                "furnace",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"properties":{"lit":["false","true"]},"solid":true,
                    "render_layer":"opaque","light_emission":{"lit=maybe":13}}"#,
            )
            .build()
            .unwrap_err();
        assert!(err.to_string().contains("maybe"), "{err}");
    }

    /// Surface drops must leave visible geometry and use the pass that emits individual quads.
    #[test]
    fn invalid_surface_drop_names_its_block() {
        for (layer, drop) in [("translucent", 16), ("opaque", 2), ("cutout", 2)]
        {
            let data = format!(
                r#"{{"solid":false,"render_layer":"{layer}","surface_drop":{drop}}}"#
            );
            let result = Fixture::new()
                .simple(
                    "liquid",
                    "block/cube_all",
                    r#"{"all":"block/stone"}"#,
                    &data,
                )
                .build();
            assert_eq!(
                result.unwrap_err(),
                RegistryError::BadSurfaceDrop {
                    block: "horizon:liquid".to_owned(),
                    drop
                }
            );
        }
    }

    /// Fluid states carry the vanilla level from their `level` property, which must list 0 to 15.
    #[test]
    fn fluids_bake_their_level_and_require_all_sixteen() {
        let levels: Vec<String> =
            (0..16).map(|level| format!(r#""{level}""#)).collect();
        let fluid = |values: &[String]| {
            Fixture::new()
                .simple(
                    "liquid",
                    "block/cube_all",
                    r#"{"all":"block/stone"}"#,
                    &format!(
                        r#"{{"solid":false,"render_layer":"translucent","view_medium":"water","fluid":{{}},"properties":{{"level":[{}]}}}}"#,
                        values.join(",")
                    ),
                )
                .build()
        };
        let registry = fluid(&levels).unwrap();
        let block = registry.block_by_name("liquid").unwrap();
        let first = registry.default_state(block);
        for level in 0..16u16 {
            let state = registry.state(BlockId(first.0 + level));
            assert_eq!(
                state.fluid.map(crate::FluidLevel::level),
                Some(level as u8)
            );
        }
        assert_eq!(
            fluid(&levels[..15]).unwrap_err(),
            RegistryError::BadFluidLevels {
                block: "horizon:liquid".to_owned()
            }
        );
    }

    /// Water must have a translucent, closed volume even without a surface drop.
    #[test]
    fn water_medium_requires_full_translucent_cubes() {
        for (model, layer, valid) in [
            ("block/slab_bottom", "translucent", false),
            ("block/cube_all", "opaque", false),
            ("block/cube_all", "translucent", true),
        ] {
            let data = format!(
                r#"{{"solid":false,"render_layer":"{layer}","view_medium":"water"}}"#
            );
            let result = Fixture::new()
                .simple("liquid", model, r#"{"all":"block/stone"}"#, &data)
                .build();
            assert_eq!(result.is_ok(), valid, "{model} in {layer}");
            if let Err(error) = result {
                assert!(error.to_string().contains("view_medium"), "{error}");
            }
        }
    }

    /// A lowered surface needs all six full boundary faces, including in every weighted choice.
    #[test]
    fn surface_drop_rejects_unsupported_model_geometry() {
        let data = r#"{"solid":false,"selectable":false,"render_layer":"translucent",
            "surface_drop":2,"properties":{"complete":["yes","no"]}}"#;
        let top = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"block/stone","cullface":"up"}}}]}"#;
        let cube = CUBE_ALL.replace("#all", "block/stone");
        for (states, model) in [
            (
                r#"{"variants":{"complete=yes":{"model":"block/log"},"":{"model":"slab"}}}"#,
                "slab",
            ),
            (
                r#"{"variants":{"":{"model":"misdirected"}}}"#,
                "misdirected",
            ),
            (
                r#"{"variants":{"":[{"model":"block/log"},{"model":"top"}]}}"#,
                "top",
            ),
            (
                r#"{"variants":{"":[{"model":"top"},{"model":"block/log"}]}}"#,
                "top",
            ),
            (
                r#"{"multipart":[{"apply":{"model":"block/log"}},{"apply":{"model":"top"}}]}"#,
                "top",
            ),
            (r#"{"multipart":[{"apply":{"model":"top"}}]}"#, "top"),
        ] {
            let error = Fixture::new()
                // The slab declares all six cullfaces just like the full cube.
                .model("slab", &cube.replace("[16,16,16]", "[16,8,16]"))
                .model("top", top)
                .model(
                    "misdirected",
                    &cube.replace(r#""cullface":"up""#, r#""cullface":"down""#),
                )
                .block("liquid", states, data)
                .build()
                .expect_err(
                    "unsupported lowered geometry must fail at bake time",
                )
                .to_string();
            assert!(
                error.contains("horizon:liquid")
                    && error.contains(&format!("horizon:{model}"))
                    && error.contains("surface_drop"),
                "{states}: {error}"
            );
        }
    }

    /// Mutually exclusive poses and partial multipart models may assemble the same complete cube.
    #[test]
    fn surface_drop_accepts_complete_composed_cubes() {
        let mut sides =
            ModelFile::from_json(&CUBE_ALL.replace("#all", "block/stone"))
                .unwrap();
        let element = sides.elements.as_mut().unwrap().first_mut().unwrap();
        assert!(element.faces.remove(&Face::Up).is_some());
        let top = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"block/stone","cullface":"up","uv":[1,1,15,15]}}}]}"#;
        let mut fixture = Fixture::new()
            .model("top", top)
            .block("water", r#"{"multipart":[{"apply":{"model":"sides"}},{"apply":[{"model":"top"},{"model":"top","y":90}]}]}"#,
                r#"{"solid":false,"render_layer":"translucent","cull_same":true,"surface_drop":2}"#);
        fixture.models.insert("sides".parse().unwrap(), sides);
        let registry = fixture.build().unwrap();
        let id =
            registry.default_state(registry.block_by_name("water").unwrap());
        assert!(
            (registry.block_of(id).exposed_height - 0.875).abs() < f32::EPSILON
        );
        let mut faces = 0;
        registry
            .state(id)
            .for_each_face_group(IVec3::ZERO, |group| faces += group.len());
        assert_eq!(faces, 6);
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
        assert!(r.state(BlockId(999)).single_face_group().is_empty());
        assert!(r.same_block(BlockId(999), BlockId::AIR));
    }

    /// A torch-like block stands on the middle of the top below or hangs on the whole wall
    /// behind it, and placement tries its sides in the order of vanilla
    /// `StandingAndWallBlockItem`; other blocks offer only their own state.
    #[test]
    fn attached_blocks_hang_on_their_holder_in_vanilla_order() {
        let r = Fixture::new()
            .simple(
                "torch",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"properties":{"facing":["up","north","east","south","west"]},
                    "solid":false,"render_layer":"cutout","behaviors":{"attach":"facing"}}"#,
            )
            .simple(
                "stone",
                "block/cube_all",
                r#"{"all":"block/stone"}"#,
                r#"{"solid":true,"render_layer":"opaque"}"#,
            )
            .build()
            .unwrap();
        let torch = r.default_state(r.block_by_name("torch").unwrap());
        let facing = |ids: Vec<BlockId>| {
            ids.into_iter()
                .map(|id| r.property(id, "facing").unwrap())
                .collect::<Vec<_>>()
        };
        let all =
            |facing: &str| r.with_property(torch, "facing", facing).unwrap();
        assert_eq!(
            ["up", "north", "east"].map(|f| r.support(all(f))),
            [
                Some((Face::Down, SupportType::Center)),
                Some((Face::South, SupportType::Full)),
                Some((Face::West, SupportType::Full)),
            ]
        );
        // On top of a block, looking down and north: standing, then the walls by the look.
        let down_north = Vec3::new(0., -0.8, -0.6);
        assert_eq!(
            facing(r.attachments(torch, Some(Face::Up), down_north)),
            ["up", "south", "west", "east", "north"]
        );
        // On a block's east face: that wall first; standing comes after every wall.
        let down_west = Vec3::new(-0.8, -0.6, 0.);
        assert_eq!(
            facing(r.attachments(torch, Some(Face::East), down_west)),
            ["east", "south", "north", "west", "up"]
        );
        // Replacing a plant keeps the look's order, and walls come first once a side
        // precedes below, even though below is second.
        let ahead_north = Vec3::new(0., -0.4, -0.9);
        assert_eq!(
            facing(r.attachments(torch, None, ahead_north)),
            ["south", "west", "east", "north", "up"]
        );
        // Under a block, looking up and north: above never holds it, so the walls lead.
        let up_north = Vec3::new(0., 0.6, -0.8);
        assert_eq!(
            facing(r.attachments(torch, Some(Face::Down), up_north)),
            ["south", "west", "east", "north", "up"]
        );
        let stone = r.default_state(r.block_by_name("stone").unwrap());
        assert_eq!(r.attachments(stone, Some(Face::Up), down_north), [stone]);
        assert_eq!(r.support(stone), None);
    }
}
