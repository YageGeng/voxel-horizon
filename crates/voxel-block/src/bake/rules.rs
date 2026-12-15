//! Compiles blockstate predicates and model choices once at registration.

use serde_json::Value;
use typed_builder::TypedBuilder;

use super::{BlockBaker, FaceQuad, ModelGeometry, SurfaceRect};
use crate::placement::PlacedForm;
use crate::state::{ModelChoice, ModelPart, StateModel};
use crate::{
    Aabb, BakedFace, BlockDef, BlockState, PlantModel, PlantVariants,
    RegistryError, ResourceLocation, VariantValue,
};

/// An implicit or explicit conjunction, a disjunction, or a property test.
enum Condition {
    All(Vec<Self>),
    Any(Vec<Self>),
    Property(String, Vec<String>),
}

impl Condition {
    /// Evaluates this tree against the decoded property values of a single state.
    fn matches(&self, values: &[(&str, &str)]) -> bool {
        match self {
            Self::All(children) => {
                children.iter().all(|child| child.matches(values))
            },
            Self::Any(children) => {
                children.iter().any(|child| child.matches(values))
            },
            Self::Property(name, allowed) => {
                values.iter().any(|(property, value)| {
                    name == property && allowed.iter().any(|v| v == value)
                })
            },
        }
    }
}

/// A declared rule and the physical shape common to its model choices.
#[derive(TypedBuilder)]
struct Rule {
    when: Condition,
    part: ModelPart,
    geometry: ModelGeometry,
    #[builder(default)]
    lowered: Option<LoweredPart>,
}

/// Boundary faces contributed by one independently selected part of a lowered surface.
struct LoweredPart {
    models: String,
    /// All candidates must contribute the same set of distinct, full-sized faces.
    sides: Option<u8>,
}

impl LoweredPart {
    /// Builds the side mask from geometry, independently of texture coordinates and AO.
    fn from_choice(model: &ResourceLocation, faces: &[BakedFace]) -> Self {
        let sides = faces.iter().try_fold(0u8, |mask, face| {
            let side = face.cull?;
            let bit = 1 << side.index();
            if mask & bit != 0 || face.normal != side.normal().as_vec3() {
                return None;
            }
            // Quarter turns change the starting corner but preserve the outward winding.
            let mut expected = FaceQuad::new(side, &Aabb::FULL).corners;
            let start = expected.iter().position(|p| *p == face.corners[0])?;
            expected.rotate_left(start);
            (face.corners == expected).then_some(mask | bit)
        });
        Self {
            models: model.to_string(),
            sides,
        }
    }
}

impl BlockBaker<'_> {
    /// Append rotations and fixed seasons only for species that declare them. The
    /// original state order is significant to terrain generation and old save names.
    pub(super) fn placement_forms(
        &self,
    ) -> Result<Vec<(usize, PlacedForm)>, RegistryError> {
        let mut forms = Vec::new();
        let facing = self.data.behaviors.as_ref().map(|b| &b.sprite_facing);
        let sprites = self
            .data
            .properties
            .get("source_sprite")
            .filter(|_| self.data.properties.len() == 1);
        if let Some(orientations) = facing {
            for name in orientations.keys() {
                if !sprites.is_some_and(|list| list.contains(name))
                    || self.states.plants.contains_key(name)
                {
                    return Err(self.bad_rule(
                        name,
                        "sprite_facing requires an existing furnishing",
                    ));
                }
            }
        }
        let sources = sprites
            .into_iter()
            .flatten()
            .map(String::as_str)
            .chain(self.data.properties.is_empty().then_some(""));
        for (offset, species) in sources.enumerate() {
            if let Some(&front) =
                facing.and_then(|entries| entries.get(species))
            {
                forms.extend(
                    crate::Face::HORIZONTAL
                        .map(|dir| (offset, PlacedForm::Facing(dir, front))),
                );
            } else if self
                .states
                .plants
                .get(species)
                .is_some_and(|plant| plant.snow.is_some())
            {
                forms.extend(
                    [false, true]
                        .map(|snow| (offset, PlacedForm::Season(snow))),
                );
            }
        }
        Ok(forms)
    }

    /// Reuse the model baker so collision, outline, face culling and UVs rotate together.
    fn rotated_sprite(
        &mut self,
        species: &str,
        degrees: u16,
    ) -> Result<Rule, RegistryError> {
        let key = format!("source_sprite={species}");
        let raw = self
            .states
            .variants
            .as_ref()
            .and_then(|variants| variants.get(&key))
            .ok_or_else(|| {
                self.bad_rule(&key, "directional sprite needs an exact model")
            })?;
        let mut value = VariantValue::try_from(raw)
            .map_err(|err| self.bad_rule(&key, err))?;
        let models = match &mut value {
            VariantValue::One(model) => std::slice::from_mut(model),
            VariantValue::Weighted(models) => models.as_mut_slice(),
        };
        for model in models {
            self.quarter(model.y)?;
            model.y = (model.y + degrees) % 360;
        }
        self.bake_rule(0, &key, Condition::All(Vec::new()), value)
    }

    /// Resolve the atlas once and reject a typo before it can silently select an item icon.
    fn validate_plants(&self, def: &BlockDef) -> Result<(), RegistryError> {
        for (name, spec) in &self.states.plants {
            let known = match def.sprite_variants() {
                Some(names) => names.contains(name),
                None => name.is_empty() && def.state_values(0).next().is_none(),
            };
            if !known {
                return Err(RegistryError::UnknownPropertyValue {
                    block: self.id.to_string(),
                    property: "source_sprite".into(),
                    value: name.clone(),
                });
            }
            if self.data.render_layer != crate::Layer::Cutout
                || self.data.solid
                || [Some(spec.normal), spec.snow].into_iter().flatten().any(
                    |set| {
                        set.wind > 10
                            || set
                                .first
                                .checked_add(u16::from(set.count.get() - 1))
                                .is_none()
                    },
                )
            {
                return Err(RegistryError::BadPlant {
                    block: self.id.to_string(),
                    sprite: name.clone(),
                });
            }
        }
        Ok(())
    }

    /// Choose the volume from the state, never from the inventory projection.
    /// Unselectable decorations still need valid rows for the renderer.
    fn bake_plant(
        &self,
        state: &mut BlockState,
        values: &[(&str, &str)],
        form: Option<PlacedForm>,
    ) -> Result<(), RegistryError> {
        let key = match values {
            [] => "",
            [("source_sprite", name)] => *name,
            _ => return Ok(()),
        };
        let Some(mut model) = self.states.plants.get(key).copied() else {
            return Ok(());
        };
        // Naturally generated roots still consult the support. A harvested
        // season fixes only the row range, never the individual pose.
        if let Some(PlacedForm::Season(snow)) = form {
            model.normal = model.variants(|| snow);
            model.snow = None;
        }
        let resolve = |set: PlantVariants| {
            set.envelope(self.plant_shapes).map_err(|rows| {
                RegistryError::MissingPlantRows {
                    state: if key.is_empty() {
                        self.id.to_string()
                    } else {
                        format!("{}[source_sprite={key}]", self.id)
                    },
                    rows,
                    available: self.plant_shapes.len(),
                }
            })
        };
        let mut bounds = resolve(model.normal)?;
        if let Some(snow) = model.snow {
            bounds = bounds.union(&resolve(snow)?);
        }
        if self.data.selectable {
            state.selection.push(bounds);
        }
        state.plant = Some(PlantModel {
            tint: self.data.biome_tint.or(model.tint),
            ..model
        });
        Ok(())
    }

    /// Combines every matching part, or just the first matching ordinary variant.
    pub(super) fn bake_states(
        &mut self,
        def: &BlockDef,
        light_shapes: &mut crate::coverage::LightShapePool,
    ) -> Result<Vec<BlockState>, RegistryError> {
        self.validate_plants(def)?;
        let rules = self.rules()?;
        let multipart = self.states.multipart.is_some();
        let mut states = Vec::with_capacity(usize::from(def.state_count));
        for offset in 0..usize::from(def.state_count) {
            let values: Vec<_> = def.state_values(offset).collect();
            let (base, form) = def.state_parts(offset);
            // Match the source species once and bake the requested local quarter turn.
            let rotated = if let (Some(turn), [("source_sprite", species)]) =
                (form.and_then(PlacedForm::rotation), values.as_slice())
            {
                Some(self.rotated_sprite(species, turn)?)
            } else {
                None
            };
            let candidates = rotated
                .as_ref()
                .map_or(rules.as_slice(), std::slice::from_ref);
            let matching: Vec<_> = candidates
                .iter()
                .filter(|rule| rule.when.matches(&values))
                .take(if multipart { usize::MAX } else { 1 })
                .collect();
            if matching.is_empty() && (!multipart || self.data.requires_cube())
            {
                return Err(RegistryError::UncoveredState {
                    block: self.id.to_string(),
                    state: values
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(","),
                });
            }
            if self.data.requires_cube() {
                self.validate_surface(&matching)?;
            }
            // Baking validated a fluid's `level` values as 0 to 15 in order.
            let fluid = self.data.fluid.as_ref().and_then(|_| {
                let (_, level) =
                    values.iter().find(|(name, _)| *name == "level")?;
                crate::FluidLevel::try_from(level.parse::<u8>().ok()?).ok()
            });
            let mut state = BlockState::builder()
                .block(self.block)
                .snow_cover(self.states.snow_cover)
                .solid(self.data.solid)
                .layer(self.data.render_layer)
                .fluid(fluid)
                .build();
            if !self.states.plants.is_empty() {
                self.bake_plant(&mut state, &values, form)?;
            }
            state.faces =
                StateModel::from_parts(matching.iter().map(|rule| &rule.part));
            // A species swatch stays fixed on every copy of its shared cutout.
            // Biome-tinted materials use the separate renderer palette.
            if state.plant.is_none()
                && let [("source_sprite", _)] = values.as_slice()
                && let Some(&tint) = self.data.tints.get(base)
                && let StateModel::Fixed(faces) = &mut state.faces
            {
                let paint = self.paints.intern(crate::Paint {
                    tint,
                    ..Default::default()
                })?;
                for face in faces {
                    face.paint = paint;
                    if let Some(tile) = &mut face.tile {
                        tile.paint = paint;
                    }
                }
            }
            let mut used_sides = 0;
            let mut surfaces: [Vec<SurfaceRect>; 6] = Default::default();
            for rule in matching {
                let (sides, repeated) = rule.part.tile_sides;
                state.overlapping_tiles |= repeated | (used_sides & sides);
                used_sides |= sides;
                if self.data.solid {
                    state.collision.extend_from_slice(&rule.geometry.boxes);
                }
                if self.data.selectable && state.plant.is_none() {
                    state
                        .selection
                        .extend_from_slice(rule.geometry.selection());
                }
                for (combined, part) in
                    surfaces.iter_mut().zip(&rule.geometry.surfaces)
                {
                    combined.extend_from_slice(part);
                }
            }
            (state.occludes, state.partial_sides) = light_shapes.bake(surfaces);
            states.push(state);
        }
        Ok(states)
    }

    /// Checks every possible multipart combination by composing the masks shared by its choices.
    fn validate_surface(
        &self,
        matching: &[&Rule],
    ) -> Result<(), RegistryError> {
        let parts = matching.iter().filter_map(|rule| rule.lowered.as_ref());
        let models = match parts.clone().try_fold(0u8, |used, part| {
            part.sides
                .filter(|sides| used & sides == 0)
                .map(|sides| used | sides)
                .ok_or(part.models.as_str())
        }) {
            Ok(0b11_1111) => return Ok(()),
            Ok(_) => parts
                .map(|part| part.models.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Err(model) => model.to_string(),
        };
        Err(RegistryError::BadSurfaceModel {
            block: self.id.to_string(),
            models,
        })
    }

    /// Compiles the two blockstate formats in file order and validates all candidate models.
    fn rules(&mut self) -> Result<Vec<Rule>, RegistryError> {
        // Copy the file reference out of `self` so the part closures can bake through `&mut self`.
        let states = self.states;
        if let Some(parts) = &states.multipart {
            if states.variants.is_some() {
                return Err(self.bad_rule(
                    "multipart",
                    "cannot declare both variants and multipart",
                ));
            }
            let parts = parts.as_array().ok_or_else(|| {
                self.bad_rule("multipart", "expected an array of parts")
            })?;
            return parts
                .iter()
                .enumerate()
                .map(|(index, part)| {
                    let key = format!("multipart[{index}]");
                    let when = match part.get("when") {
                        Some(value) => self.condition(&key, value)?,
                        None => Condition::All(Vec::new()),
                    };
                    let apply = part
                        .get("apply")
                        .ok_or_else(|| self.bad_rule(&key, "missing apply"))?;
                    let value = VariantValue::try_from(apply)
                        .map_err(|error| self.bad_rule(&key, error))?;
                    self.bake_rule(index, &key, when, value)
                })
                .collect();
        }
        let values = self
            .states
            .variant_list()
            .map_err(|bad| self.bad_rule(&bad.key, bad.error))?;
        values
            .into_iter()
            .enumerate()
            .map(|(index, (key, value))| {
                let when = Condition::All(
                    self.parse_key(&key)?
                        .into_iter()
                        .map(|(property, value)| {
                            Condition::Property(property, vec![value])
                        })
                        .collect(),
                );
                self.bake_rule(index, &key, when, value)
            })
            .collect()
    }

    /// Resolves all alternatives and retains their shared geometry separately from their faces.
    fn bake_rule(
        &mut self,
        index: usize,
        key: &str,
        when: Condition,
        value: VariantValue,
    ) -> Result<Rule, RegistryError> {
        let variants = match value {
            VariantValue::One(model) => vec![model],
            VariantValue::Weighted(variants) => variants,
        };
        let mut choices = Vec::with_capacity(variants.len());
        let mut geometry: Option<ModelGeometry> = None;
        let mut lowered: Option<LoweredPart> = None;
        let mut end = 0u32;
        let mut tile_sides = (0u8, 0u8);
        for (candidate, variant) in variants.iter().enumerate() {
            end = end.checked_add(variant.weight.get()).ok_or_else(|| {
                self.bad_rule(key, "total model weight exceeds u32")
            })?;
            let (faces, shape) = self.bake_model(variant)?;
            if let Some(first) = &geometry {
                if !first.equivalent(&shape) {
                    return Err(self.bad_rule(key, format!("candidate {candidate} ({}) has different bounds or face occlusion", variant.model)));
                }
            } else {
                geometry = Some(shape);
            }
            // A greedy mask holds only one quad per side and cell. Flag possible
            // overlap within a choice, but never count exclusive choices against one another.
            let mut present = 0u8;
            for tile in faces.iter().filter_map(|face| face.tile) {
                let side = 1 << tile.side.index();
                tile_sides.1 |= present & side;
                present |= side;
            }
            tile_sides.0 |= present;
            if self.data.requires_cube() {
                let part = LoweredPart::from_choice(&variant.model, &faces);
                match &mut lowered {
                    None => lowered = Some(part),
                    // Different masks cannot both complete the same set of other parts.
                    Some(first)
                        if first.sides.is_some()
                            && first.sides != part.sides =>
                    {
                        first.sides = None;
                        first.models =
                            format!("{}, {}", first.models, part.models);
                    },
                    Some(_) => {},
                }
            }
            choices.push(ModelChoice { end, faces });
        }
        let geometry = geometry.ok_or_else(|| {
            self.bad_rule(
                key,
                "model array must contain at least one candidate",
            )
        })?;
        Ok(Rule::builder()
            .when(when)
            .geometry(geometry)
            .lowered(lowered)
            .part(ModelPart {
                index,
                choices: choices.into(),
                tile_sides,
            })
            .build())
    }

    /// Parses the nested multipart grammar; sibling entries form an implicit conjunction.
    fn condition(
        &self,
        key: &str,
        value: &Value,
    ) -> Result<Condition, RegistryError> {
        let object =
            value.as_object().filter(|v| !v.is_empty()).ok_or_else(|| {
                self.bad_rule(key, "when requires a nonempty object")
            })?;
        let mut clauses = Vec::with_capacity(object.len());
        for (property, operand) in object {
            let clause = match property.as_str() {
                "AND" | "OR" => {
                    let operands = operand
                        .as_array()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| {
                            self.bad_rule(
                                key,
                                format!("{property} requires a nonempty array"),
                            )
                        })?;
                    let children = operands
                        .iter()
                        .map(|v| self.condition(key, v))
                        .collect::<Result<_, _>>()?;
                    if property == "AND" {
                        Condition::All(children)
                    } else {
                        Condition::Any(children)
                    }
                },
                _ => {
                    let known = self.data.properties.get(property).ok_or_else(
                        || {
                            self.bad_rule(
                                key,
                                format!("unknown property `{property}`"),
                            )
                        },
                    )?;
                    let alternatives = operand.as_str().ok_or_else(|| {
                        self.bad_rule(
                            key,
                            format!("expected a string for `{property}`"),
                        )
                    })?;
                    let mut allowed = Vec::new();
                    for choice in alternatives.split('|') {
                        if choice.is_empty()
                            || !known.iter().any(|v| v == choice)
                        {
                            return Err(self.bad_rule(key, format!("unknown or empty value `{choice}` for property `{property}`")));
                        }
                        allowed.push(choice.to_owned());
                    }
                    Condition::Property(property.clone(), allowed)
                },
            };
            clauses.push(clause);
        }
        Ok(Condition::All(clauses))
    }

    /// Attaches the block id and the original variant key or multipart index to a rule error.
    fn bad_rule(&self, key: &str, reason: impl ToString) -> RegistryError {
        RegistryError::BadVariant {
            block: self.id.to_string(),
            key: key.to_owned(),
            reason: reason.to_string(),
        }
    }
}
