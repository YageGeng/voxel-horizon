//! Running a model's `@player_ctrl_<slot>` function in its slot: the function picks the
//! animation and says, by its return code, whether to play, stop, pause or hand on.

use std::sync::Arc;

use typed_builder::TypedBuilder;

use super::BLEND;
use super::layer::{Frame, Layer, Transition, Want};
use super::select::Found;
use crate::animation::{AnimationSet, LoopMode};
use crate::molang::{ControllerCommand, Env, Program};
use crate::pose::Pose;

/// `ctrl.state_continue`: play what the function picked.
const CONTINUE: i64 = 2;

/// `ctrl.state_stop`: fade out.
const STOP: i64 = 3;

/// `ctrl.state_pause`: keep time but give no bones.
const PAUSE: i64 = 4;

/// A controller function in progress.
#[derive(TypedBuilder)]
pub(super) struct CodedRun {
    /// Sounds issued by this script before it chooses an animation.
    #[builder(default)]
    idle_sound_owner: Option<Arc<()>>,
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
    /// Consumed by the next selection, even when it occurs in a later frame.
    reload: bool,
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
        Self::builder()
            .program(program)
            .request(Request::default())
            .layer(Layer::new(BLEND, false, false))
            .build()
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
        self.layer
            .bind_sound_context(&mut self.idle_sound_owner, frame.env);
        let done = self.layer.done();
        frame.env.ctrl.all_finished = done;
        frame.env.ctrl.any_finished = done;
        let mut own_transition = None;
        let mut apply = |command: ControllerCommand<'_>, env: &mut Env<'_>| {
            match command {
                ControllerCommand::Select(name, mode) => {
                    let want = self
                        .request
                        .want(animations, name, mode)
                        .blending(own_transition.as_ref().or(transition));
                    if !self.layer.select(want, frame.committed) {
                        return;
                    }
                },
                ControllerCommand::Reset => self.layer.reset(),
                ControllerCommand::Reload => {
                    self.request.reload = true;
                    return;
                },
                ControllerCommand::Transition(seconds) => {
                    own_transition =
                        (seconds >= 0.).then(|| Transition::from(seconds));
                    return;
                },
            }
            // Only real changes retire prior voices. Later calls bind directly to the new iteration.
            self.idle_sound_owner = None;
            self.layer
                .bind_sound_context(&mut self.idle_sound_owner, env);
        };
        let code =
            self.program.evaluate(frame.env, Some(&mut apply)).trunc() as i64;
        let want = match code {
            CONTINUE | PAUSE => Want::Keep,
            STOP => {
                self.idle_sound_owner = None;
                Want::Stop
            },
            // A script can hand animation selection back and still own its independent sounds.
            _ => Want::Stop,
        };
        self.layer.tick(want, code == PAUSE, frame, work, None);
        matches!(code, CONTINUE | STOP | PAUSE)
    }

    /// Gives the slot's bones back while something else drives the slot.
    pub(super) fn stop(&mut self, frame: &mut Frame<'_, '_>, work: &mut Pose) {
        self.idle_sound_owner = None;
        self.layer.tick(Want::Stop, false, frame, work, None);
    }
}

impl Request {
    /// What to play for the function's selection: the same animation keeps going unless
    /// the loop mode changed or it asked for a reload.
    fn want(
        &mut self,
        animations: &AnimationSet,
        name: &Arc<str>,
        mode: Option<LoopMode>,
    ) -> Want<'_> {
        let reload = std::mem::take(&mut self.reload);
        let changed = self.asked.as_ref().is_none_or(|(asked, asked_mode)| {
            asked != name || *asked_mode != mode
        });
        if changed {
            // Looked up only when the request changes: functions ask every frame.
            self.found = animations.get_key_value(name).map(Found::from);
            self.asked = Some((Arc::clone(name), mode));
        }
        match &self.found {
            Some(found) => {
                let (name, animation) = found.parts();
                Want::Play {
                    name,
                    animation,
                    restart: changed || reload,
                    transition: None,
                    mode,
                }
            },
            None => Want::Stop,
        }
    }
}
