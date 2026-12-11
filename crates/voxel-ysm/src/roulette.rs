//! The animation roulette: the wheel of extra animations, sub-wheels and config buttons a
//! model declares in its `ysm.json` properties (`extra_animation`,
//! `extra_animation_classify` and `extra_animation_buttons`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value as Json};
use typed_builder::TypedBuilder;

use crate::molang::{Program, VariableLayout};

/// The key of the slot that goes back up a level.
const RETURN: &str = "#return";

/// A model's roulette.
#[derive(Clone, Debug, Default)]
pub struct Roulette {
    /// The top wheel's slots, in file order.
    pub root: Vec<Slot>,
    /// Sub-wheels' slots by id.
    pub wheels: HashMap<String, Vec<Slot>>,
    /// Config buttons by id.
    pub buttons: HashMap<String, ConfigButton>,
}

/// One slot of a wheel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Plays the extra animation `name`.
    Animation {
        /// The animation.
        name: String,
        /// Its display name.
        label: String,
    },
    /// Opens sub-wheel `id`.
    Wheel {
        /// The sub-wheel.
        id: String,
        /// Its display name.
        label: String,
    },
    /// Opens config button `id`'s panel; the button's name labels it.
    Button {
        /// The button.
        id: String,
    },
    /// Goes back up a level.
    Return,
}

/// A config button: a named panel of forms.
#[derive(Clone, Debug)]
pub struct ConfigButton {
    /// Display name.
    pub name: String,
    /// The panel's controls, in file order.
    pub forms: Vec<ConfigForm>,
}

/// One control of a config panel.
#[derive(Clone, Debug, TypedBuilder)]
pub struct ConfigForm {
    /// Heading.
    pub title: String,
    /// Explanation.
    pub description: String,
    /// The lowercased model variable it edits, such as `v.size`.
    pub var: String,
    /// The kind of control.
    pub kind: FormKind,
}

/// The kind of a config control.
#[derive(Clone, Debug)]
pub enum FormKind {
    /// A slider.
    Range {
        /// Increment.
        step: f32,
        /// Lowest value.
        min: f32,
        /// Highest value.
        max: f32,
    },
    /// A switch writing 0 or 1.
    Checkbox,
    /// Options, each running a statement; the option whose index equals the variable is
    /// chosen.
    Radio {
        /// Each option's label and the statement it runs; one that failed to compile runs
        /// nothing but keeps its place, since the chosen option is found by index.
        options: Vec<(String, Arc<Program>)>,
        /// Every variable the options may assign, the form's own included, sorted.
        writes: Vec<String>,
    },
}

impl ConfigForm {
    /// Every variable it may change, to save and restore its effect: the radio's options
    /// may assign more than its own.
    pub fn writes(&self) -> impl Iterator<Item = &str> {
        let names = match &self.kind {
            FormKind::Radio { writes, .. } => writes.as_slice(),
            FormKind::Range { .. } | FormKind::Checkbox => {
                std::slice::from_ref(&self.var)
            },
        };
        names.iter().map(String::as_str)
    }
}

/// Reads a roulette, compiling radio statements against the model's variables.
pub(crate) struct RouletteReader<'a> {
    /// The model's variable slots.
    pub layout: &'a mut VariableLayout,
    /// Builtin names nothing answers.
    pub unknown: &'a mut BTreeSet<String>,
    /// What was left out, and why.
    pub report: &'a mut Vec<String>,
}

impl RouletteReader<'_> {
    /// Reads the top wheel `root`, the sub-wheels `classify` and the config `buttons`.
    pub(crate) fn read(
        &mut self,
        root: &Map<String, Json>,
        classify: &[Json],
        buttons: &[Json],
    ) -> Roulette {
        let buttons: HashMap<_, _> = buttons
            .iter()
            .filter_map(|button| self.button(button))
            .collect();
        let mut wheels = Vec::new();
        for wheel in classify {
            let id = wheel.get("id").and_then(Json::as_str);
            let slots = wheel.get("extra_animation").and_then(Json::as_object);
            match id.zip(slots) {
                Some(found) => wheels.push(found),
                None => self
                    .report
                    .push(format!("sub-wheel without an id: {wheel}")),
            }
        }
        let ids: HashSet<&str> = wheels.iter().map(|(id, _)| *id).collect();
        let wheels = wheels
            .iter()
            .map(|(id, slots)| {
                ((*id).to_owned(), self.slots(slots, &ids, &buttons))
            })
            .collect();
        let root = self.slots(root, &ids, &buttons);
        Roulette {
            root,
            wheels,
            buttons,
        }
    }

    /// One wheel's slots; slots without a label or naming no known sub-wheel or button are
    /// left out.
    fn slots(
        &mut self,
        map: &Map<String, Json>,
        wheels: &HashSet<&str>,
        buttons: &HashMap<String, ConfigButton>,
    ) -> Vec<Slot> {
        let mut slots = Vec::new();
        for (key, value) in map {
            let Some(label) = value.as_str().filter(|label| !label.is_empty())
            else {
                continue;
            };
            let slot = if key == RETURN {
                Slot::Return
            } else if let Some(id) = key.strip_prefix('#') {
                if !wheels.contains(id) {
                    self.report.push(format!("no sub-wheel {key}"));
                    continue;
                }
                Slot::Wheel {
                    id: id.to_owned(),
                    label: label.to_owned(),
                }
            } else if let Some(id) = label.strip_prefix('#') {
                if !buttons.contains_key(id) {
                    self.report.push(format!("no config button {label}"));
                    continue;
                }
                Slot::Button { id: id.to_owned() }
            } else {
                Slot::Animation {
                    name: key.clone(),
                    label: label.to_owned(),
                }
            };
            slots.push(slot);
        }
        slots
    }

    /// A config button and its id.
    fn button(&mut self, json: &Json) -> Option<(String, ConfigButton)> {
        let Some(id) = json.get("id").and_then(Json::as_str) else {
            self.report
                .push(format!("config button without an id: {json}"));
            return None;
        };
        let forms = json
            .get("config_forms")
            .and_then(Json::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let button = ConfigButton {
            name: Self::text(json, "name"),
            forms: forms
                .iter()
                .filter_map(|form| self.form(id, form))
                .collect(),
        };
        Some((id.to_owned(), button))
    }

    /// One control of button `id`; controls that edit no variable are left out.
    fn form(&mut self, id: &str, json: &Json) -> Option<ConfigForm> {
        let title = Self::text(json, "title");
        let description = Self::text(json, "description");
        let raw = Self::text(json, "value");
        let var = raw.to_ascii_lowercase();
        let is_variable = var.strip_prefix("v.").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        });
        if !is_variable {
            self.report.push(format!(
                "config button {id}: `{raw}` in {title} is not a variable"
            ));
            return None;
        }
        // Give the variable a slot even when no animation reads it, so its value persists.
        self.layout.slot(&var);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "slider bounds are small numbers"
        )]
        let number = |key: &str, default: f32| {
            json.get(key)
                .and_then(Json::as_f64)
                .map_or(default, |n| n as f32)
        };
        let kind = json.get("type").and_then(Json::as_str).unwrap_or_default();
        let kind = match kind {
            "range" => FormKind::Range {
                step: number("step", 0.1),
                min: number("min", 0.),
                max: number("max", 1.),
            },
            "checkbox" => FormKind::Checkbox,
            "radio" => {
                let labels = json
                    .get("labels")
                    .and_then(Json::as_object)
                    .into_iter()
                    .flatten();
                let mut options = Vec::new();
                for (label, source) in labels {
                    let source = source.as_str().unwrap_or_default();
                    let program =
                        Program::compile(source, self.layout, self.unknown)
                            .unwrap_or_else(|error| {
                                self.report.push(format!(
                            "config button {id}: option {label}: {error}"
                        ));
                                Program::default()
                            });
                    options.push((label.clone(), Arc::new(program)));
                }
                let mut writes: Vec<String> = options
                    .iter()
                    .flat_map(|(_, program)| program.assigned(self.layout))
                    .map(str::to_owned)
                    .chain([var.clone()])
                    .collect();
                writes.sort_unstable();
                writes.dedup();
                FormKind::Radio { options, writes }
            },
            _ => {
                self.report.push(format!(
                    "config button {id}: unknown form type `{kind}`"
                ));
                return None;
            },
        };
        Some(
            ConfigForm::builder()
                .title(title)
                .description(description)
                .var(var)
                .kind(kind)
                .build(),
        )
    }

    /// The string member `key` of `json`, or empty.
    fn text(json: &Json, key: &str) -> String {
        json.get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}
