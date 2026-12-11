//! Running a model's `@player_ctrl_<slot>` function in its slot: the function picks the
//! animation and says, by its return code, whether to play, stop, pause or hand on.

use std::sync::Arc;

use typed_builder::TypedBuilder;

use super::BLEND_IN;
use super::layer::{Frame, Layer, Transition, Want};
use super::select::Found;
use crate::animation::{AnimationSet, LoopMode};
use crate::molang::{Actions, Program};
use crate::pose::Pose;

/// `ctrl.state_continue`: play what the function picked.
const CONTINUE: i64 = 2;

/// `ctrl.state_stop`: fade out.
const STOP: i64 = 3;

/// `ctrl.state_pause`: keep time but give no bones.
const PAUSE: i64 = 4;

/// A controller function in progress.
pub(super) struct CodedRun {
    /// The function.
    program: Arc<Program>,
    /// The animation it last asked for.
    request: Request,
    /// What it plays: replacing what is below, in the animation's own loop mode, even in a
    /// slot whose built-in layer adds or always loops.
    layer: Layer,
}

/// The animation and loop mode a function last asked for, and that animation.
#[derive(Default)]
struct Request {
    /// The name and loop mode asked for.
    asked: Option<(Arc<str>, Option<LoopMode>)>,
    /// The animation, looked up when the request changed.
    found: Option<Found>,
}

/// What a controller function reads and plays into this frame.
#[derive(TypedBuilder)]
pub(super) struct CodedFrame<'c, 'f, 'e> {
    /// The model's animations, which the function names.
    animations: &'c AnimationSet,
    /// How a new animation blends in when the function sets no length.
    #[builder(default)]
    transition: Option<&'c Transition>,
    /// The frame.
    frame: &'c mut Frame<'f, 'e>,
}

impl CodedRun {
    /// `program`, not yet run.
    pub(super) fn new(program: Arc<Program>) -> Self {
        Self {
            program,
            request: Request::default(),
            layer: Layer::new(Transition::Linear(BLEND_IN), false, false),
        }
    }

    /// Runs the function for one frame over `work`; false if it hands the slot on.
    pub(super) fn tick(
        &mut self,
        ctx: CodedFrame<'_, '_, '_>,
        work: &mut Pose,
    ) -> bool {
        let CodedFrame {
            animations,
            transition,
            frame,
        } = ctx;
        let done = self.layer.done();
        frame.env.ctrl.all_finished = done;
        frame.env.ctrl.any_finished = done;
        frame.env.actions = Some(Actions::default());
        #[expect(
            clippy::cast_possible_truncation,
            reason = "return codes are small integers"
        )]
        let code = self.program.eval(frame.env).trunc() as i64;
        let actions = frame.env.actions.take().unwrap_or_default();
        if actions.reset {
            self.layer.reset();
        }
        let want = match code {
            CONTINUE => self.request.want(animations, &actions),
            STOP => Want::Stop,
            PAUSE => Want::Keep,
            _ => {
                // The slot goes back to the built-in controller; what this played fades.
                self.layer.tick(Want::Stop, false, frame, work, None);
                return false;
            },
        };
        let own = actions.transition.filter(|seconds| *seconds >= 0.).map(
            |seconds| {
                if seconds > 0. {
                    Transition::Linear(seconds)
                } else {
                    Transition::Instant
                }
            },
        );
        let want = want.blending(own.as_ref().or(transition));
        self.layer.tick(want, code == PAUSE, frame, work, None);
        true
    }

    /// Gives the slot's bones back while something else drives the slot.
    pub(super) fn stop(&mut self, frame: &mut Frame<'_, '_>, work: &mut Pose) {
        self.layer.tick(Want::Stop, false, frame, work, None);
    }
}

impl Request {
    /// What to play for the function's `actions`: the same animation keeps going unless
    /// the loop mode changed or it asked for a reload.
    fn want(
        &mut self,
        animations: &AnimationSet,
        actions: &Actions,
    ) -> Want<'_> {
        let Some((name, mode)) = &actions.animation else {
            return Want::Keep;
        };
        let changed = self.asked.as_ref().is_none_or(|(asked, asked_mode)| {
            asked != name || asked_mode != mode
        });
        if changed {
            // Looked up only when the request changes: functions ask every frame.
            self.found = animations.get_key_value(name).map(Found::from);
            self.asked = Some((Arc::clone(name), *mode));
        }
        match &self.found {
            Some(found) => {
                let (name, animation) = found.parts();
                Want::Play {
                    name,
                    animation,
                    restart: changed || actions.reload,
                    transition: None,
                    mode: *mode,
                }
            },
            None => Want::Stop,
        }
    }
}
