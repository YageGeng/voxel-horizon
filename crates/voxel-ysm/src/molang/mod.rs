//! Molang as YSM 2.x models use it: source is compiled once at load into a tree whose names
//! are already resolved to variable slots and builtins, then evaluated every frame.

mod builtin;
mod eval;
mod lexer;
mod parser;
mod system;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use glam::Vec3;
use typed_builder::TypedBuilder;

use crate::animation::LoopMode;
use crate::controller::HandInput;
use crate::geometry::Skeleton;
use crate::pose::Pose;
use crate::{EntityState, MainState};
use parser::{Expr, Parser, Stmt};
use system::Systems;

/// A Molang value. Missing values (never-set variables, `a ? b` with a false condition) are
/// [`Value::Unset`], which reads as 0 but lets `??` pick its right side.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    /// No value.
    #[default]
    Unset,
    /// A number.
    Number(f32),
    /// A single-quoted string.
    Text(Arc<str>),
    /// A vector, such as a bone's rotation; `.x`, `.y` and `.z` read its components.
    Vector(Vec3),
}

impl Value {
    /// The value as a number: unset and strings read 0.
    #[must_use]
    pub fn number(&self) -> f32 {
        match self {
            Self::Number(n) => *n,
            Self::Unset | Self::Text(_) | Self::Vector(_) => 0.,
        }
    }

    /// The value as a condition: non-zero numbers and non-empty strings are true.
    #[must_use]
    pub fn truthy(&self) -> bool {
        match self {
            Self::Unset => false,
            Self::Number(n) => *n != 0.,
            Self::Text(text) => !text.is_empty(),
            Self::Vector(_) => true,
        }
    }
}

impl From<f32> for Value {
    /// A computed number; NaN becomes 0 as in YSM.
    fn from(n: f32) -> Self {
        Self::Number(if n.is_nan() { 0. } else { n })
    }
}

impl From<bool> for Value {
    /// A Molang boolean: 1 or 0.
    fn from(value: bool) -> Self {
        Self::Number(f32::from(value))
    }
}

/// Assigns every entity variable (`v.*`) and every named physics system a slot, shared by
/// all programs of one model.
#[derive(Clone, Debug, Default)]
pub struct VariableLayout {
    /// Slot by lowercased name (`v.foo`, `v.roaming.bar`).
    slots: HashMap<String, u16>,
    /// Shared slots, used when a config script needs the same inputs in both private pose contexts.
    roaming: Vec<u16>,
    /// Slot by system key: kind, name and arguments, exactly as written.
    systems: HashMap<String, u16>,
}

impl VariableLayout {
    /// The slot of `name`, allocating one on first use.
    pub fn slot(&mut self, name: &str) -> u16 {
        let next = u16::try_from(self.slots.len()).unwrap_or(u16::MAX);
        *self
            .slots
            .entry(name.to_ascii_lowercase())
            .or_insert_with_key(|name| {
                if name.starts_with("v.roaming.") {
                    self.roaming.push(next);
                }
                next
            })
    }

    /// The name of variable `slot`.
    pub(crate) fn name(&self, slot: u16) -> Option<&str> {
        self.slots
            .iter()
            .find(|(_, s)| **s == slot)
            .map(|(name, _)| name.as_str())
    }

    /// The slot of `name`, if any program uses it.
    #[must_use]
    pub(crate) fn find(&self, name: &str) -> Option<u16> {
        self.slots.get(&name.to_ascii_lowercase()).copied()
    }

    /// The slot of the `ysm.first_order`/`ysm.second_order` system identified by `key` (its
    /// kind, name and arguments), allocating one on first use. Keys are compared exactly,
    /// unlike variable names.
    pub(crate) fn system(&mut self, key: &str) -> u16 {
        let next = u16::try_from(self.systems.len()).unwrap_or(u16::MAX);
        *self.systems.entry(key.to_owned()).or_insert(next)
    }

    /// How many variable slots exist.
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether no variable has a slot.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

/// One entity's variable values and physics systems, indexed by [`VariableLayout`] slot.
#[derive(Clone, Debug, Default)]
pub struct Variables {
    /// Each variable's value.
    values: Vec<Value>,
    /// The named physics systems.
    systems: Systems,
    /// Empty between evaluations; its capacity is reused by the next program on this pose.
    temps: Vec<Value>,
}

impl Variables {
    /// All of `layout`'s variables, unset, and no system sampled yet.
    #[must_use]
    pub fn new(layout: &VariableLayout) -> Self {
        Self {
            values: vec![Value::Unset; layout.len()],
            systems: Systems::new(layout.systems.len()),
            temps: Vec::new(),
        }
    }

    /// Starts a frame `dt` seconds after the last, so each physics system advances once.
    pub fn begin(&mut self, dt: f32) {
        self.systems.begin(dt);
    }

    /// Copies just the roaming inputs for a separately evaluated config script.
    pub(crate) fn snapshot_roaming(
        &mut self,
        source: &Self,
        layout: &VariableLayout,
    ) {
        for &slot in &layout.roaming {
            self.set(slot, source.get(slot));
        }
    }

    /// The number in `slot`; unset values read 0.
    #[must_use]
    pub(crate) fn number(&self, slot: u16) -> f32 {
        self.get(slot).number()
    }

    /// Stores the number `value` in `slot`.
    pub(crate) fn set_number(&mut self, slot: u16, value: f32) {
        self.set(slot, Value::from(value));
    }

    /// The value in `slot`.
    fn get(&self, slot: u16) -> Value {
        self.values
            .get(usize::from(slot))
            .cloned()
            .unwrap_or_default()
    }

    /// Stores `value` in `slot`, growing for slots allocated after this set was made.
    fn set(&mut self, slot: u16, value: Value) {
        let slot = usize::from(slot);
        if slot >= self.values.len() {
            self.values.resize(slot + 1, Value::Unset);
        }
        if let Some(cell) = self.values.get_mut(slot) {
            *cell = value;
        }
    }
}

/// Everything a program reads and writes while it runs.
#[derive(TypedBuilder)]
pub struct Env<'a> {
    /// Optional host queue for model sound operations.
    #[builder(default)]
    pub sounds: Option<&'a mut Vec<crate::sound::SoundEvent>>,
    /// The playback lifetime of the program currently executing.
    #[builder(default)]
    pub(crate) sound_scope: crate::sound::SoundScope,
    /// The entity's variables.
    pub vars: &'a mut Variables,
    /// Arm programs borrow the wearer's authoritative roaming storage; body programs use `vars`.
    #[builder(default, setter(strip_option))]
    pub(crate) roaming_vars: Option<&'a mut Variables>,
    /// The entity's state this frame.
    pub state: &'a EntityState,
    /// Wall-clock frame interval for `ysm.fps`, independent of animation and physics time.
    #[builder(default = state.delta_time)]
    pub render_dt: f32,
    /// The main controller's state this frame, for `ctrl.*`.
    pub main: MainState,
    /// The local time of the animation being sampled, for `q.anim_time`.
    pub anim_time: f32,
    /// The entity's random source.
    pub rng: &'a mut fastrand::Rng,
    /// YSM 2.x division: `x / 0` is 0 (models whose `origin_ver` is below 3).
    pub legacy_division: bool,
    /// The model's bones as last committed, for `ysm.bone_*`; without them every bone
    /// reads as missing.
    #[builder(default, setter(strip_option))]
    pub bones: Option<BoneView<'a>>,
    /// The name of the texture shown, for `ysm.texture_name`.
    #[builder(default, setter(strip_option))]
    pub texture: Option<&'a Arc<str>>,
    /// What the controller being run sees of its own playback.
    #[builder(default)]
    pub ctrl: CtrlView,
    /// What a controller function asks of its slot; `None` outside one, where `ctrl.*`
    /// actions do nothing.
    #[builder(default)]
    pub actions: Option<Actions>,
    /// What each hand (main, off) holds and does, for `ctrl.hold`, `ctrl.use` and
    /// `ctrl.swing`.
    #[builder(default, setter(strip_option))]
    pub hands: Option<[&'a HandInput; 2]>,
}

/// What a controller function asked of its slot this frame.
#[derive(Clone, Debug, Default, PartialEq, TypedBuilder)]
pub struct Actions {
    /// `ctrl.set_animation`: the animation and the loop mode in place of its own.
    #[builder(default)]
    pub animation: Option<(Arc<str>, Option<LoopMode>)>,
    /// `ctrl.indicate_reload`: start the animation over even if it plays.
    #[builder(default)]
    pub reload: bool,
    /// `ctrl.reset`: drop what plays at once, without a fade.
    #[builder(default)]
    pub reset: bool,
    /// `ctrl.set_beginning_transition_length`: seconds the next animation blends in.
    #[builder(default)]
    pub transition: Option<f32>,
}

/// A controller instruction after its arguments have been evaluated.
pub(crate) enum ControllerCommand<'a> {
    Select(&'a Arc<str>, Option<LoopMode>),
    Reload,
    Reset,
    Transition(f32),
}

/// A running controller applies each instruction before the script evaluates the next expression.
pub(crate) type ControllerHandler<'a> =
    dyn FnMut(ControllerCommand<'_>, &mut Env<'_>) + 'a;

impl Actions {
    /// Collects the most recent requests for callers that evaluate a program without a live controller.
    fn record(&mut self, command: ControllerCommand<'_>) {
        match command {
            ControllerCommand::Select(name, mode) => {
                self.animation = Some((Arc::clone(name), mode))
            },
            ControllerCommand::Reload => self.reload = true,
            ControllerCommand::Reset => self.reset = true,
            ControllerCommand::Transition(seconds) => {
                self.transition = Some(seconds)
            },
        }
    }
}

/// What a controller's programs read of its playback: `q.all_animations_finished`,
/// `q.any_animation_finished` and `ctrl.playing_extra_animation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CtrlView {
    /// Every animation it plays has played through.
    pub all_finished: bool,
    /// Some animation it plays has played through.
    pub any_finished: bool,
    /// The roulette's extra animation plays.
    pub extra_playing: bool,
}

/// A skeleton and a pose of it, which `ysm.bone_rot`, `bone_pos` and `bone_scale` read.
#[derive(Clone, Copy, Debug)]
pub struct BoneView<'a> {
    /// The bones' rest transforms.
    pub skeleton: &'a Skeleton,
    /// Each bone's offset from rest: the previous frame's.
    pub pose: &'a Pose,
}

impl BoneView<'_> {
    /// What `query` reads of bone `bone`, in the units keyframes are written in; `None`
    /// for a bone the skeleton lacks.
    fn read(self, query: parser::BoneQuery, bone: u16) -> Option<Vec3> {
        use crate::frame::YsmFrame as _;
        let rest = self.skeleton.bones.get(usize::from(bone))?;
        let offset = self.pose.bone(bone);
        Some(match query {
            parser::BoneQuery::Rotation => {
                (rest.rotation + offset.rotation).to_bedrock_rotation()
            },
            parser::BoneQuery::Position => offset.position.to_bedrock_point(),
            parser::BoneQuery::Scale => offset.scale,
        })
    }
}

/// Source that does not compile.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum MolangError {
    /// A character that starts no token, or an unterminated string.
    #[error("unexpected character at byte {at}")]
    Lex {
        /// Byte offset in the source.
        at: usize,
    },
    /// Tokens that form no expression.
    #[error("expected {expected} at byte {at}")]
    Parse {
        /// Byte offset in the source.
        at: usize,
        /// What the parser wanted there.
        expected: &'static str,
    },
}

/// A compiled Molang program; the default one does nothing.
#[derive(Clone, Debug, Default)]
pub struct Program {
    /// The statements in order.
    body: Vec<Stmt>,
    /// How many `t.*` slots it uses.
    temps: u16,
}

impl Program {
    /// Builds anonymous playback statements directly from Bedrock effect objects, preserving literal names.
    pub(crate) fn effects(
        value: Option<&serde_json::Value>,
    ) -> impl Iterator<Item = Self> {
        value
            .into_iter()
            .flat_map(|v| {
                v.as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(v))
            })
            .filter_map(|v| {
                v.get("effect")?.as_str().filter(|name| !name.is_empty())
            })
            .map(|name| Self {
                body: vec![Stmt::Sound(Arc::from(name))],
                temps: 0,
            })
    }

    /// Compiles `src`, giving its `v.*` names slots in `layout`. Builtin names this runtime
    /// does not know compile to 0 and are added to `unknown`.
    pub fn compile(
        src: &str,
        layout: &mut VariableLayout,
        unknown: &mut BTreeSet<String>,
    ) -> Result<Self, MolangError> {
        Self::compile_for(src, layout, unknown, None)
    }

    /// [`Self::compile`] for a program of a model with `skeleton`, whose `ysm.bone_*` calls
    /// name its bones; without one every bone reads as missing.
    pub(crate) fn compile_for(
        src: &str,
        layout: &mut VariableLayout,
        unknown: &mut BTreeSet<String>,
        skeleton: Option<&Skeleton>,
    ) -> Result<Self, MolangError> {
        let tokens = lexer::Token::tokenize(src)?;
        let (body, temps) =
            Parser::new(tokens, layout, unknown, skeleton).program()?;
        Ok(Self { body, temps })
    }

    /// The program's value: what `return` gives, else its last expression statement's. The
    /// result is always finite; unset values and strings read 0.
    pub fn eval(&self, env: &mut Env<'_>) -> f32 {
        self.evaluate(env, None)
    }

    /// Runs controller commands inline so later expressions observe the active animation lifetime.
    pub(crate) fn evaluate<'e>(
        &self,
        env: &'e mut Env<'_>,
        controller: Option<&'e mut ControllerHandler<'e>>,
    ) -> f32 {
        let value =
            eval::Machine::new(env, self.temps, controller).program(&self.body);
        let number = value.number();
        if number.is_finite() { number } else { 0. }
    }

    /// The names of the entity variables it may assign, resolved through `layout`.
    pub(crate) fn assigned<'l>(
        &self,
        layout: &'l VariableLayout,
    ) -> impl Iterator<Item = &'l str> {
        let mut slots = BTreeSet::new();
        for stmt in &self.body {
            stmt.assigned(&mut slots);
        }
        slots.into_iter().filter_map(|slot| layout.name(slot))
    }

    /// The number this program always gives, when it is a bare literal.
    #[must_use]
    pub fn constant(&self) -> Option<f32> {
        match self.body.as_slice() {
            [Stmt::Expr(Expr::Const(Value::Number(n)))] => Some(*n),
            _ => None,
        }
    }
}
