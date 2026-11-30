//! Compiles blockstate predicates and model choices once at registration.

use serde_json::Value;

use super::{BlockBaker, ModelGeometry, SurfaceRect};
use crate::state::{ModelChoice, ModelPart, StateModel};
use crate::{BlockDef, BlockState, RegistryError, VariantValue};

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
            }
            Self::Any(children) => {
                children.iter().any(|child| child.matches(values))
            }
            Self::Property(name, allowed) => {
                values.iter().any(|(property, value)| {
                    name == property && allowed.iter().any(|v| v == value)
                })
            }
        }
    }
}

/// A declared rule and the physical shape common to its model choices.
struct Rule {
    when: Condition,
    part: ModelPart,
    geometry: ModelGeometry,
}

impl BlockBaker<'_> {
    /// Combines every matching part, or just the first matching ordinary variant.
    pub(super) fn bake_states(
        &self,
        def: &BlockDef,
    ) -> Result<Vec<BlockState>, RegistryError> {
        let rules = self.rules()?;
        let multipart = self.states.multipart.is_some();
        let mut states = Vec::with_capacity(usize::from(def.state_count));
        for offset in 0..usize::from(def.state_count) {
            let values: Vec<_> = def.state_values(offset).collect();
            let matching: Vec<_> = rules
                .iter()
                .filter(|rule| rule.when.matches(&values))
                .take(if multipart { usize::MAX } else { 1 })
                .collect();
            if matching.is_empty() && !multipart {
                return Err(RegistryError::UncoveredState {
                    block: self.id.to_string(),
                    state: values
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(","),
                });
            }
            let mut state = BlockState::builder()
                .block(self.block)
                .solid(self.data.solid)
                .layer(self.data.render_layer)
                .build();
            state.faces =
                StateModel::from_parts(matching.iter().map(|rule| &rule.part));
            let mut used_sides = 0;
            let mut surfaces: [Vec<SurfaceRect>; 6] = Default::default();
            for rule in matching {
                let (sides, repeated) = rule.part.tile_sides;
                state.overlapping_tiles |= repeated | (used_sides & sides);
                used_sides |= sides;
                if self.data.solid {
                    state.collision.extend_from_slice(&rule.geometry.boxes);
                }
                if self.data.selectable {
                    state.selection.extend_from_slice(&rule.geometry.boxes);
                }
                for (combined, part) in
                    surfaces.iter_mut().zip(&rule.geometry.surfaces)
                {
                    combined.extend_from_slice(part);
                }
            }
            state.occludes =
                surfaces.map(|side| SurfaceRect::FULL.covered_by(&side));
            states.push(state);
        }
        Ok(states)
    }

    /// Compiles the two blockstate formats in file order and validates all candidate models.
    fn rules(&self) -> Result<Vec<Rule>, RegistryError> {
        if let Some(parts) = &self.states.multipart {
            if self.states.variants.is_some() {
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
        &self,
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
            choices.push(ModelChoice { end, faces });
        }
        let geometry = geometry.ok_or_else(|| {
            self.bad_rule(
                key,
                "model array must contain at least one candidate",
            )
        })?;
        Ok(Rule {
            when,
            geometry,
            part: ModelPart {
                index,
                choices: choices.into(),
                tile_sides,
            },
        })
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
                }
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
                }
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
