//! Running one of the model's Bedrock controllers in its slot: the state machine and the
//! animations of the state it is in.

use std::sync::Arc;

use typed_builder::TypedBuilder;

use super::layer::{Frame, Layer, Mix, Transition, Want};
use super::table::{BedrockController, MAX_DEPTH, StateKind};
use crate::pose::Pose;

/// What a controller does with its slot this frame.
pub(super) enum Outcome {
    /// It plays its own state.
    Played,
    /// It is in a `ysm-builtin` state: the next controller drives the slot, a new
    /// animation blending in by this transition.
    Builtin(Option<Transition>),
}

/// A Bedrock controller in progress.
#[derive(TypedBuilder)]
pub(super) struct BedrockRun {
    /// Lifetime shared by this state's entry, exit and declared sound effects.
    #[builder(default)]
    sound_owner: Option<Arc<()>>,
    /// The controller.
    def: Arc<BedrockController>,
    /// The state it is in; `None` before it starts, or when its initial state is missing.
    #[builder(default)]
    state: Option<usize>,
    /// Whether it has entered its initial state.
    #[builder(default)]
    started: bool,
    /// One layer per animation of the state; extra ones are still fading out.
    #[builder(default)]
    layers: Vec<Layer>,
    /// Whether each layer's animation applied last frame (its condition held).
    #[builder(default)]
    applied: Vec<bool>,
    /// The child controller a `ysm-entry-*` state runs.
    #[builder(default)]
    child: Option<Box<BedrockRun>>,
    /// The states passed this frame, to stop a loop of empty states.
    #[builder(default)]
    visited: Vec<bool>,
    /// What this frame's state has written, so its animations add up.
    #[builder(default)]
    mix: Mix,
}

impl BedrockRun {
    /// `def`, not yet started.
    pub(super) fn new(def: Arc<BedrockController>) -> Self {
        Self::builder().def(def).build()
    }

    /// Takes this frame's transitions, then says whether the controller plays its state or
    /// hands the slot on. Children are looked up in `all`.
    pub(super) fn settle(
        &mut self,
        all: &[Arc<BedrockController>],
        depth: u8,
        frame: &mut Frame<'_, '_>,
    ) -> Outcome {
        frame.env.sound_context(&mut self.sound_owner);
        let def = Arc::clone(&self.def);
        // Whether it entered a state this frame, which a ysm-builtin state's blend is for.
        let mut entered = false;
        if !self.started {
            self.started = true;
            if let Some(initial) = def.initial {
                self.enter(initial, all, frame);
                entered = true;
            }
        }
        let Some(mut current) = self.state else {
            return Outcome::Played;
        };
        self.visited.clear();
        self.visited.resize(def.states.len(), false);
        if let Some(seen) = self.visited.get_mut(current) {
            *seen = true;
        }
        // A state without animations takes its next transition at once; reaching a state
        // already passed this frame stops short of it.
        while let Some(state) = def.states.get(current) {
            (frame.env.ctrl.all_finished, frame.env.ctrl.any_finished) =
                self.finished();
            let next = state
                .transitions
                .iter()
                .find(|(condition, _)| condition.eval(frame.env) != 0.)
                .map(|(_, to)| *to);
            let Some(next) = next else {
                break;
            };
            if self.visited.get(next).copied().unwrap_or(true) {
                break;
            }
            if let Some(seen) = self.visited.get_mut(next) {
                *seen = true;
            }
            self.enter(next, all, frame);
            entered = true;
            current = next;
            if def
                .states
                .get(next)
                .is_some_and(|state| !state.animations.is_empty())
            {
                break;
            }
        }
        let Some(state) = def.states.get(current) else {
            return Outcome::Played;
        };
        match (&state.kind, &mut self.child) {
            (StateKind::Builtin, _) => {
                Outcome::Builtin(entered.then(|| state.blend.clone()))
            },
            (StateKind::Entry(_), Some(child)) if depth < MAX_DEPTH => {
                child.settle(all, depth + 1, frame)
            },
            _ => Outcome::Played,
        }
    }

    /// Plays this frame of the state settled on over `work`.
    pub(super) fn play(
        &mut self,
        depth: u8,
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
    ) {
        let def = Arc::clone(&self.def);
        let state = self.state.and_then(|state| def.states.get(state));
        if let (Some(StateKind::Entry(_)), Some(child)) =
            (state.map(|state| &state.kind), &mut self.child)
            && depth < MAX_DEPTH
        {
            child.play(depth + 1, frame, work);
        }
        self.mix.reset(work.0.len());
        for (i, layer) in self.layers.iter_mut().enumerate() {
            frame.env.sound_context(&mut self.sound_owner);
            let animation = state.and_then(|state| state.animations.get(i));
            let on = animation.is_some_and(|animation| {
                animation.found.is_some()
                    && animation
                        .condition
                        .as_ref()
                        .is_none_or(|condition| condition.eval(frame.env) != 0.)
            });
            if let Some(applied) = self.applied.get_mut(i) {
                *applied = on;
            }
            layer.tick(Want::Keep, !on, frame, work, Some(&mut self.mix));
        }
    }

    /// Runs nested exit handlers from the innermost state outward under the transition's new scope.
    fn exit(&mut self, frame: &mut Frame<'_, '_>) {
        if let Some(mut child) = self.child.take() {
            child.exit(frame);
        }
        if let Some(previous) = self.state.and_then(|i| self.def.states.get(i))
        {
            for program in &previous.on_exit {
                program.eval(frame.env);
            }
        }
    }

    /// Enters state `state`: runs its `on_entry`, starts its animations from the current
    /// pose and its child controller from its start.
    fn enter(
        &mut self,
        state: usize,
        all: &[Arc<BedrockController>],
        frame: &mut Frame<'_, '_>,
    ) {
        let def = Arc::clone(&self.def);
        self.sound_owner = None;
        frame.env.sound_context(&mut self.sound_owner);
        // The previous state is already silent; exit and entry effects share the incoming lifetime.
        self.exit(frame);
        self.state = Some(state);
        let Some(state) = def.states.get(state) else {
            return;
        };
        for program in &state.on_entry {
            program.eval(frame.env);
        }
        let count = state.animations.len();
        if self.layers.len() < count {
            self.layers.resize_with(count, || {
                Layer::new(Transition::Instant, false, false)
            });
        }
        for (i, layer) in self.layers.iter_mut().enumerate() {
            match state.animations.get(i).and_then(|a| a.found.as_ref()) {
                Some(found) => {
                    let (name, animation) = found.parts();
                    layer.start(
                        name,
                        animation,
                        frame.committed,
                        Some(&state.blend),
                    );
                },
                None => layer.stop(),
            }
        }
        // Until its conditions are next read, a state's animations count as applying.
        self.applied.clear();
        self.applied.extend((0..self.layers.len()).map(|i| {
            state.animations.get(i).is_some_and(|a| a.found.is_some())
        }));
        self.child = match state.kind {
            StateKind::Entry(Some(child)) => all
                .get(child)
                .map(|child| Box::new(Self::new(Arc::clone(child)))),
            _ => None,
        };
    }

    /// (all, any) of the state's animations that applied last frame have played through;
    /// both true when none applied.
    fn finished(&self) -> (bool, bool) {
        let mut done = self
            .layers
            .iter()
            .zip(&self.applied)
            .filter(|(_, applied)| **applied)
            .map(|(layer, _)| layer.done())
            .peekable();
        if done.peek().is_none() {
            return (true, true);
        }
        let (mut all, mut any) = (true, false);
        for done in done {
            all &= done;
            any |= done;
        }
        (all, any)
    }
}
