//! The animation roulette: the wheel of extra animations, sub-wheels and config buttons a
//! model declares in its `ysm.json` properties (`extra_animation`,
//! `extra_animation_classify` and `extra_animation_buttons`).

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use elsa::sync::FrozenMap;

use serde_json::{Map, Value as Json};
use typed_builder::TypedBuilder;

use crate::molang::{Program, VariableLayout};
use crate::pack::ModelText;

/// The key of the slot that goes back up a level.
const RETURN: &str = "#return";

/// A model's roulette.
#[derive(Clone, Debug, Default, TypedBuilder)]
pub struct Roulette {
    /// The top wheel's slots, in file order.
    pub root: Vec<Slot>,
    /// Sub-wheels' slots by id.
    pub wheels: HashMap<String, Vec<Slot>>,
    /// Config buttons by id.
    pub buttons: HashMap<String, ConfigButton>,
    /// Button aliases and return labels, indexed by slot identity.
    #[builder(default)]
    pub root_labels: Vec<SlotLabel>,
    /// Button aliases and return labels for each sub-wheel.
    #[builder(default)]
    pub wheel_labels: HashMap<String, Vec<SlotLabel>>,
    /// Snapshot for the borrowed label API. Normal rendering reads directly from slots.
    #[doc(hidden)]
    #[builder(default, setter(skip))]
    pub standalone: StandaloneLabels,
}

/// Retains individually requested standalone labels for the lifetime of the roulette.
#[derive(Clone, Debug, Default)]
pub struct StandaloneLabels(FrozenMap<Arc<SlotLabel>, Arc<SlotLabel>>);

/// A standalone label for callers that retain it separately from its slot.
#[derive(Clone, Debug, PartialEq, Eq, Hash, TypedBuilder)]
#[builder(
    builder_method(vis = ""),
    builder_type(vis = ""),
    build_method(vis = "")
)]
pub struct SlotLabel {
    /// Target of a button override; the return slot has no button.
    #[builder(default)]
    button: Option<String>,
    original: String,
    key: String,
    #[builder(default)]
    wheel: Option<String>,
}

impl SlotLabel {
    /// Resolves this authored label in its original wheel.
    #[must_use]
    pub fn text<'a>(&'a self, language: ModelText<'a>) -> &'a str {
        language.slot(self.wheel.as_deref(), &self.key, &self.original)
    }
}

impl Roulette {
    /// Returns a standalone label for the slot currently at this position.
    /// Use `slot_text` when drawing to borrow live text and supply the interface's back label.
    #[must_use]
    pub fn label(
        &self,
        wheel: Option<&str>,
        index: usize,
    ) -> Option<&SlotLabel> {
        let slot = match wheel {
            Some(id) => self.wheels.get(id)?,
            None => &self.root,
        }
        .get(index)?;
        let (key, original) = self.display(wheel, slot, "Back");
        let label = Arc::new(
            SlotLabel::builder()
                .key(key.into_owned())
                .original(original.to_owned())
                .wheel(wheel.map(str::to_owned))
                .build(),
        );
        // Intern by content so editing or inserting slots cannot invalidate previously borrowed labels.
        Some(self.standalone.0.insert_with_key(label, Arc::clone))
    }

    /// Looks up the authored display data by action identity, independent of page order.
    fn authored(
        &self,
        wheel: Option<&str>,
        button: Option<&str>,
    ) -> Option<&SlotLabel> {
        let labels = match wheel {
            Some(id) => self.wheel_labels.get(id)?,
            None => &self.root_labels,
        };
        labels
            .binary_search_by(|label| label.button.as_deref().cmp(&button))
            .ok()
            .and_then(|i| labels.get(i))
    }

    /// Resolves a slot from its current action and wheel, falling back to the slot or button's own text.
    #[must_use]
    pub fn slot_text<'a>(
        &'a self,
        wheel: Option<&str>,
        slot: &'a Slot,
        language: ModelText<'a>,
        back: &'a str,
    ) -> &'a str {
        let (key, text) = self.display(wheel, slot, back);
        language.slot(wheel, &key, text)
    }

    /// Returns this slot's manifest key and live fallback, borrowing ordinary labels directly.
    fn display<'a>(
        &'a self,
        wheel: Option<&str>,
        slot: &'a Slot,
        back: &'a str,
    ) -> (Cow<'a, str>, &'a str) {
        match slot {
            Slot::Animation { name, label } => (name.as_str().into(), label),
            Slot::Wheel { id, label } => (format!("#{id}").into(), label),
            Slot::Button { id } | Slot::ButtonAlias { id, .. } => {
                let key = match slot {
                    Slot::ButtonAlias { key, .. } => key.as_str(),
                    _ => self
                        .authored(wheel, Some(id))
                        .map_or(id.as_str(), |label| &label.key),
                };
                let fallback = self
                    .buttons
                    .get(id)
                    .map_or(id.as_str(), |button| button.name.as_str());
                (key.into(), fallback)
            },
            Slot::Return => (
                RETURN.into(),
                self.authored(wheel, None)
                    .map_or(back, |label| &label.original),
            ),
        }
    }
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
    /// Another slot opening the same button in this wheel, with its own translation key.
    ButtonAlias {
        /// The config button to open.
        id: String,
        /// The alias in this wheel's manifest.
        key: String,
    },
    /// Goes back up a level.
    Return,
}

impl Slot {
    /// The target of either kind of config button.
    #[must_use]
    pub fn button_id(&self) -> Option<&str> {
        match self {
            Self::Button { id } | Self::ButtonAlias { id, .. } => Some(id),
            _ => None,
        }
    }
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
    /// YSM field path using the form's original manifest index.
    #[builder(default)]
    pub language_key: String,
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
        let mut children = HashMap::new();
        let mut wheel_labels = HashMap::new();
        for &(id, slots) in &wheels {
            let (slots, labels) = self.slots(slots, Some(id), &ids, &buttons);
            children.insert(id.to_owned(), slots);
            if !labels.is_empty() {
                wheel_labels.insert(id.to_owned(), labels);
            }
        }
        let (root, root_labels) = self.slots(root, None, &ids, &buttons);
        Roulette::builder()
            .root(root)
            .wheels(children)
            .buttons(buttons)
            .root_labels(root_labels)
            .wheel_labels(wheel_labels)
            .build()
    }

    /// One wheel's slots; slots without a label or naming no known sub-wheel or button are
    /// left out.
    fn slots(
        &mut self,
        map: &Map<String, Json>,
        wheel: Option<&str>,
        wheels: &HashSet<&str>,
        buttons: &HashMap<String, ConfigButton>,
    ) -> (Vec<Slot>, Vec<SlotLabel>) {
        let mut slots = Vec::new();
        let mut labels = Vec::new();
        let mut seen_buttons = HashSet::new();
        for (key, value) in map {
            let Some(label) = value.as_str().filter(|label| !label.is_empty())
            else {
                continue;
            };
            let mut target = None;
            let mut fallback = None;
            let slot = if key == RETURN {
                fallback = Some(label);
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
                let Some(button) = buttons.get(id) else {
                    self.report.push(format!("no config button {label}"));
                    continue;
                };
                if seen_buttons.insert(id) {
                    fallback = Some(button.name.as_str());
                    target = Some(id.to_owned());
                    Slot::Button { id: id.to_owned() }
                } else {
                    Slot::ButtonAlias {
                        id: id.to_owned(),
                        key: key.clone(),
                    }
                }
            } else {
                Slot::Animation {
                    name: key.clone(),
                    label: label.to_owned(),
                }
            };
            if let Some(original) = fallback {
                labels.push(
                    SlotLabel::builder()
                        .button(target)
                        .original(original.to_owned())
                        .key(key.clone())
                        .wheel(wheel.map(str::to_owned))
                        .build(),
                );
            }
            slots.push(slot);
        }
        labels.sort_unstable_by(|a, b| a.button.cmp(&b.button));
        (slots, labels)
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
                .enumerate()
                .filter_map(|(index, form)| self.form(id, index, form))
                .collect(),
        };
        Some((id.to_owned(), button))
    }

    /// One control of button `id`; controls that edit no variable are left out.
    fn form(
        &mut self,
        id: &str,
        index: usize,
        json: &Json,
    ) -> Option<ConfigForm> {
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
                .language_key(format!("properties.extra_animation_buttons.{id}.config_forms.{index}"))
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
