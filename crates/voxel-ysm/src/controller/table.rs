//! A model's own controllers: its Bedrock controller files and `@player_ctrl_<slot>`
//! function files, plus the lifecycle events that run before the animation slots.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde_json::Value as Json;
use typed_builder::TypedBuilder;

use super::layer::Transition;
use super::select::Found;
use super::slot::SlotKey;
use crate::animation::AnimationSet;
use crate::geometry::Skeleton;
use crate::molang::{Env, Program, VariableLayout};

/// The state a Bedrock controller starts in when it names none.
const DEFAULT_STATE: &str = "default";

/// A state that hands its slot back to the next controller for the frame.
const BUILTIN_STATE: &str = "ysm-builtin";

/// The prefix of a state that runs a child controller.
const ENTRY_STATE: &str = "ysm-entry-";

/// How deep child controllers (`ysm-entry-*` states) nest below a slot's controller.
pub(super) const MAX_DEPTH: u8 = 5;

/// The model's controllers, by slot.
#[derive(Clone, Debug, Default)]
pub struct Controllers {
    /// The slots the model drives, in the order they run.
    pub slots: Vec<ControllerSlot>,
    /// Every Bedrock controller read, which child states refer to by index.
    pub(crate) all: Vec<Arc<BedrockController>>,
    /// Lifecycle handlers in model-relative filename order, shared by all wearers.
    pub events: PlayerEvents,
}

/// All subscribers run for each event; return ends only the current handler.
#[derive(Clone, Debug, Default)]
pub struct PlayerEvents {
    /// Runs once with the new wearer's restored configuration and first frame state.
    pub init: Vec<Program>,
    /// Runs before animation controllers on each body update, including the first.
    pub update: Vec<Program>,
}

impl PlayerEvents {
    /// Runs the pre-animation phase once per body update, after the wearer's settings are restored.
    pub(super) fn run(
        &self,
        env: &mut Env<'_>,
        first_frame: bool,
        sound_owner: &mut Option<Arc<()>>,
    ) {
        let init = if first_frame {
            self.init.as_slice()
        } else {
            &[]
        };
        if !init.is_empty() || !self.update.is_empty() {
            env.sound_context(sound_owner);
            for handler in init.iter().chain(&self.update) {
                handler.eval(env);
            }
        }
    }
}

/// One slot the model drives, and with what.
#[derive(Clone, Debug)]
pub struct ControllerSlot {
    /// Which slot.
    pub key: SlotKey,
    /// The Bedrock controller of that name, which wins over the function.
    pub bedrock: Option<Arc<BedrockController>>,
    /// The `@player_ctrl_<slot>` function.
    pub coded: Option<Arc<Program>>,
}

/// A Bedrock controller: a state machine whose states play animations.
#[derive(Debug)]
pub struct BedrockController {
    /// The state it starts in; `None` when its initial state is missing, so it plays
    /// nothing yet still holds its slot.
    pub initial: Option<usize>,
    /// Its states.
    pub(crate) states: Vec<State>,
}

/// One state of a Bedrock controller.
#[derive(Debug, TypedBuilder)]
pub(crate) struct State {
    /// What it plays, each under an optional condition.
    pub animations: Vec<StateAnimation>,
    /// Conditions and the states they lead to, in declared order.
    pub transitions: Vec<(Program, usize)>,
    /// Runs when the state is entered.
    pub on_entry: Vec<Program>,
    /// Runs when the state is left.
    pub on_exit: Vec<Program>,
    /// How its animations blend in.
    pub blend: Transition,
    /// Whether it is an ordinary state, hands back to the next controller, or runs a
    /// child.
    pub kind: StateKind,
}

/// One animation of a state.
#[derive(Debug)]
pub(crate) struct StateAnimation {
    /// The animation; `None` when the model lacks it.
    pub found: Option<Found>,
    /// Plays only while this holds; always without one.
    pub condition: Option<Program>,
}

/// What kind of state a state is.
#[derive(Debug)]
pub(crate) enum StateKind {
    /// Plays its animations.
    Plain,
    /// `ysm-builtin`: hands the slot to the next controller.
    Builtin,
    /// `ysm-entry-<child>`: runs the controller `<parent>.<child>`, by index into
    /// [`Controllers::all`]; `None` when there is none.
    Entry(Option<usize>),
}

/// Reads controllers, compiling their Molang against the model's variables.
#[derive(TypedBuilder)]
pub(crate) struct TableReader<'a> {
    /// The model's animations, completed.
    animations: &'a AnimationSet,
    /// The body's bones, which `ysm.bone_*` names.
    skeleton: &'a Skeleton,
    /// The model's variable slots.
    layout: &'a mut VariableLayout,
    /// Builtin names nothing answers.
    unknown: &'a mut BTreeSet<String>,
    /// What was left out, and why.
    report: &'a mut Vec<String>,
}

impl TableReader<'_> {
    /// The table of the controller files `files` (path and contents, in the order the
    /// index lists them; a later controller replaces an earlier one of the same name) and
    /// the function files among `functions` (model path and source).
    pub(crate) fn read<'f>(
        mut self,
        files: impl IntoIterator<Item = (&'f str, &'f [u8])>,
        functions: impl IntoIterator<Item = (&'f str, &'f [u8])>,
    ) -> Controllers {
        let mut declared: BTreeMap<String, &Json> = BTreeMap::new();
        let parsed: Vec<(&str, Json)> = files
            .into_iter()
            .filter_map(|(path, bytes)| match serde_json::from_slice(bytes) {
                Ok(json) => Some((path, json)),
                Err(error) => {
                    self.report
                        .push(format!("controller file {path}: {error}"));
                    None
                },
            })
            .collect();
        for (_, json) in &parsed {
            let controllers = json
                .get("animation_controllers")
                .and_then(Json::as_object)
                .into_iter()
                .flatten();
            for (name, controller) in controllers {
                declared.insert(name.clone(), controller);
            }
        }
        let index: HashMap<&str, usize> = declared
            .keys()
            .enumerate()
            .map(|(i, name)| (name.as_str(), i))
            .collect();
        let mut children = BTreeSet::new();
        let all: Vec<Arc<BedrockController>> = declared
            .iter()
            .map(|(name, json)| {
                Arc::new(self.controller(name, json, &index, &mut children))
            })
            .collect();
        let mut slots: BTreeMap<SlotKey, ControllerSlot> = BTreeMap::new();
        for ((name, _), controller) in declared.iter().zip(&all) {
            match SlotKey::parse(name) {
                Some(key) => {
                    if controller.nests_past(&all, 0) {
                        self.report.push(format!(
                            "controller {name} nests children deeper than \
                             {MAX_DEPTH}; the deeper ones do not run"
                        ));
                    }
                    slots
                        .entry(key.clone())
                        .or_insert_with(|| ControllerSlot::empty(key))
                        .bedrock = Some(Arc::clone(controller));
                },
                None if children.contains(name.as_str()) => {},
                None => self
                    .report
                    .push(format!("controller {name} drives no slot")),
            }
        }
        let events = self.functions(functions, &mut slots);
        Controllers {
            slots: slots.into_values().collect(),
            all,
            events,
        }
    }

    /// Collects every lifecycle subscriber; a controller slot keeps its first file by path.
    fn functions<'f>(
        &mut self,
        functions: impl IntoIterator<Item = (&'f str, &'f [u8])>,
        slots: &mut BTreeMap<SlotKey, ControllerSlot>,
    ) -> PlayerEvents {
        let mut events = PlayerEvents::default();
        let mut functions: Vec<_> = functions.into_iter().collect();
        functions.sort_unstable_by_key(|(path, _)| *path);
        let mut taken = BTreeSet::new();
        for (path, bytes) in functions {
            let filename = path.rsplit('/').next().unwrap_or(path);
            let stem = filename.trim_end_matches(".molang");
            let Some((_, event)) = stem.split_once('@') else {
                self.report.push(format!(
                    "function {path}: fn.* functions are not supported"
                ));
                continue;
            };
            let event = event.to_lowercase();
            let subscribers = match event.as_str() {
                "player_init" => Some(&mut events.init),
                "player_update" => Some(&mut events.update),
                _ => None,
            };
            if let Some(subscribers) = subscribers {
                if let Some(program) =
                    self.compile(&String::from_utf8_lossy(bytes), path)
                {
                    subscribers.push(program);
                }
                continue;
            }
            let Some(key) = SlotKey::of_event(&event) else {
                self.report.push(format!(
                    "function {path}: unsupported event {event}"
                ));
                continue;
            };
            if !taken.insert(key.clone()) {
                self.report.push(format!(
                    "function {path} repeats the controller of slot {}",
                    key.name
                ));
                continue;
            }
            let source = String::from_utf8_lossy(bytes);
            let Some(program) = self.compile(&source, path) else {
                continue;
            };
            slots
                .entry(key.clone())
                .or_insert_with(|| ControllerSlot::empty(key))
                .coded = Some(Arc::new(program));
        }
        events
    }

    /// Reads the controller `name` from `json`; child states look their controllers up
    /// in `index` and are recorded in `children`.
    fn controller<'n>(
        &mut self,
        name: &str,
        json: &Json,
        index: &HashMap<&'n str, usize>,
        children: &mut BTreeSet<&'n str>,
    ) -> BedrockController {
        let states_json = json.get("states").and_then(Json::as_object);
        let names: Vec<&str> = states_json
            .into_iter()
            .flatten()
            .map(|(state, _)| state.as_str())
            .collect();
        let initial_name = json
            .get("initial_state")
            .and_then(Json::as_str)
            .unwrap_or(DEFAULT_STATE);
        let initial = names.iter().position(|n| *n == initial_name);
        // An empty controller is how a model switches a slot off; only a missing named
        // state is a mistake.
        if initial.is_none() && !names.is_empty() {
            self.report
                .push(format!("controller {name} has no state {initial_name}"));
        }
        let states = states_json
            .into_iter()
            .flatten()
            .map(|(state, body)| {
                let place = format!("controller {name} state {state}");
                State::builder()
                    .animations(self.animations(body, &place))
                    .transitions(self.transitions(body, &names, &place))
                    .on_entry(
                        self.scripts(body.get("on_entry"), &place)
                            .into_iter()
                            .chain(Program::effects(body.get("sound_effects")))
                            .collect(),
                    )
                    .on_exit(self.scripts(body.get("on_exit"), &place))
                    .blend(Self::blend(body.get("blend_transition")))
                    .kind(self.kind(name, state, index, children))
                    .build()
            })
            .collect();
        BedrockController { initial, states }
    }

    /// What kind of state `state` of controller `name` is; a child state looks its
    /// controller up in `index` and records it in `children`.
    fn kind<'n>(
        &mut self,
        name: &str,
        state: &str,
        index: &HashMap<&'n str, usize>,
        children: &mut BTreeSet<&'n str>,
    ) -> StateKind {
        if state == BUILTIN_STATE {
            return StateKind::Builtin;
        }
        let Some(child) = state.strip_prefix(ENTRY_STATE) else {
            return StateKind::Plain;
        };
        let full = format!("{name}.{child}");
        let found = index.get_key_value(full.as_str());
        if found.is_none() {
            self.report.push(format!(
                "controller {name} state {state}: no controller {full}"
            ));
        }
        StateKind::Entry(found.map(|(child, i)| {
            children.insert(*child);
            *i
        }))
    }

    /// The transitions of a state `body`: conditions and the indices in `names` of the
    /// states they lead to, in declared order; those to missing states are reported.
    fn transitions(
        &mut self,
        body: &Json,
        names: &[&str],
        place: &str,
    ) -> Vec<(Program, usize)> {
        body.get("transitions")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_object)
            .flatten()
            .filter_map(|(target, condition)| {
                let Some(to) = names.iter().position(|n| n == target) else {
                    self.report.push(format!("{place}: no state {target}"));
                    return None;
                };
                Some((self.condition(condition, place)?, to))
            })
            .collect()
    }

    /// The animations of a state `body`: names, or single-entry objects of name and
    /// condition.
    fn animations(&mut self, body: &Json, place: &str) -> Vec<StateAnimation> {
        let entries = body
            .get("animations")
            .and_then(Json::as_array)
            .into_iter()
            .flatten();
        entries
            .filter_map(|entry| match entry {
                Json::String(name) => Some((name.as_str(), None)),
                Json::Object(map) => map
                    .iter()
                    .next()
                    .map(|(name, condition)| (name.as_str(), Some(condition))),
                _ => None,
            })
            .map(|(name, condition)| {
                let found =
                    self.animations.get_key_value(name).map(Found::from);
                if found.is_none() {
                    self.report.push(format!("{place}: no animation {name}"));
                }
                let condition =
                    condition.and_then(|c| self.condition(c, place));
                StateAnimation { found, condition }
            })
            .collect()
    }

    /// A condition: an expression, or a boolean or number literal; blank is true.
    fn condition(&mut self, condition: &Json, place: &str) -> Option<Program> {
        let source = match condition {
            Json::String(source) if !source.trim().is_empty() => source.clone(),
            Json::Bool(value) => value.to_string(),
            Json::Number(number) => number.to_string(),
            _ => "1".to_owned(),
        };
        self.compile(&source, place)
    }

    /// The scripts of `on_entry` or `on_exit`: one program per string.
    fn scripts(&mut self, json: Option<&Json>, place: &str) -> Vec<Program> {
        json.and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .filter_map(|source| self.compile(source, place))
            .collect()
    }

    /// A `blend_transition`: seconds, or (seconds, old pose weight) points.
    fn blend(json: Option<&Json>) -> Transition {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "transition times and weights are small"
        )]
        match json {
            Some(Json::Number(seconds)) => {
                Transition::from(seconds.as_f64().unwrap_or(0.) as f32)
            },
            Some(Json::Object(points)) => {
                let mut points: Vec<(f32, f32)> = points
                    .iter()
                    .filter_map(|(time, weight)| {
                        Some((time.parse().ok()?, weight.as_f64()? as f32))
                    })
                    .collect();
                points.sort_by(|a, b| a.0.total_cmp(&b.0));
                if points.len() < 2 {
                    Transition::Instant
                } else {
                    Transition::Curve(points.into())
                }
            },
            _ => Transition::Instant,
        }
    }

    /// Compiles `source`, reporting a failure at `place`.
    fn compile(&mut self, source: &str, place: &str) -> Option<Program> {
        Program::compile_for(
            source,
            self.layout,
            self.unknown,
            Some(self.skeleton),
        )
        .inspect_err(|error| {
            self.report.push(format!("{place}: `{source}`: {error}"));
        })
        .ok()
    }
}

impl BedrockController {
    /// Whether a child chain below this controller, running at `depth`, goes deeper than
    /// [`MAX_DEPTH`]. Children's names extend their parent's, so chains cannot loop.
    fn nests_past(&self, all: &[Arc<Self>], depth: u8) -> bool {
        self.states.iter().any(|state| match state.kind {
            StateKind::Entry(Some(child)) => {
                depth >= MAX_DEPTH
                    || all
                        .get(child)
                        .is_some_and(|child| child.nests_past(all, depth + 1))
            },
            _ => false,
        })
    }
}

impl ControllerSlot {
    /// A slot `key` driven by nothing yet.
    fn empty(key: SlotKey) -> Self {
        Self {
            key,
            bedrock: None,
            coded: None,
        }
    }
}
