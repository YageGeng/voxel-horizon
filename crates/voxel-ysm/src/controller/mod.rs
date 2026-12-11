//! YSM's built-in controller chain for players: pre-parallel layers, the main state, each
//! hand's hold, the swing, the use and parallel layers, then the head turns to the view.

mod layer;
mod select;

use std::sync::Arc;

use typed_builder::TypedBuilder;

use crate::animation::AnimationSet;
use crate::molang::{BoneView, Env, Program, Variables};
use crate::pack::Pack;
use crate::pose::Pose;
use crate::{EntityState, MainState};
use layer::{Frame, Layer, Want};
pub use select::HandInput;
use select::{Found, HandAnimations, Side};

/// Seconds the main, hold and use controllers take to blend a new animation in.
const BLEND_IN: f32 = 0.1;

/// Ground speed above which an unlocked extra animation stops, in blocks per second.
const EXTRA_INTERRUPT_SPEED: f32 = 0.1;

/// The most the head turns from the body, in degrees.
const MAX_HEAD_YAW: f32 = 85.;

/// What the controllers read this frame.
#[derive(TypedBuilder)]
pub struct FrameInput<'a> {
    /// The entity's state.
    pub state: &'a EntityState,
    /// The main (right) hand.
    pub main_hand: &'a HandInput,
    /// The off (left) hand.
    pub off_hand: &'a HandInput,
    /// Seconds since the last frame.
    pub dt: f32,
    /// Whether moving leaves the roulette's extra animation playing.
    #[builder(default)]
    pub extra_locked: bool,
}

/// A layer that always plays one animation: a `parallel` or `pre_parallel` slot.
struct Parallel {
    /// The animation it plays.
    found: Found,
    /// Its controller.
    layer: Layer,
}

impl Parallel {
    /// The slots `<prefix>0`..`<prefix>7` that `set` fills with something to play;
    /// `additive` layers add their rotation to the layers below.
    fn all(set: &AnimationSet, prefix: &str, additive: bool) -> Vec<Self> {
        (0..8)
            .filter_map(|n| set.get_key_value(&format!("{prefix}{n}")))
            .filter(|(_, a)| !a.tracks.is_empty() || !a.timeline.is_empty())
            .map(|found| Self {
                found: Found::from(found),
                layer: Layer::new(0., additive, false),
            })
            .collect()
    }

    /// Plays each of `parallels` for one frame.
    fn tick_all(
        parallels: &mut [Self],
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
    ) {
        for parallel in parallels {
            let want = Want::found(Some(parallel.found.parts()), false);
            parallel.layer.tick(want, false, frame, work);
        }
    }
}

/// One entity's animation state: its variables, its controllers and its poses.
#[derive(TypedBuilder)]
// Built only by `Animator::new`; its fields are crate-private types.
#[builder(
    builder_method(vis = ""),
    builder_type(vis = ""),
    build_method(vis = "")
)]
pub struct Animator {
    /// The model.
    pack: Arc<Pack>,
    /// The body's `v.*` values.
    vars: Variables,
    /// The name of the texture shown, for `ysm.texture_name`.
    #[builder(default)]
    texture: Arc<str>,
    /// The first-person arms' `v.*` values.
    arm_vars: Variables,
    /// The entity's random source.
    rng: fastrand::Rng,
    /// The body's `pre_parallel` layers.
    pre_parallel: Vec<Parallel>,
    /// The animation of each main state: its own, else `idle`.
    mains: Vec<(MainState, Found)>,
    /// The main controller.
    main: Layer,
    /// The roulette's extra animation, which stands in for the main controller.
    extra: Layer,
    /// Each hand's animations (main, off).
    hands: [HandAnimations; 2],
    /// Each hand's hold (main, off).
    holds: [Layer; 2],
    /// Either hand's swing.
    swing: Layer,
    /// The main hand's use.
    use_main: Layer,
    /// The body's `parallel` layers.
    parallel: Vec<Parallel>,
    /// The first-person arms' `parallel` layers.
    arm_parallel: Vec<Parallel>,
    /// The bones the view turns.
    head: Vec<u16>,
    /// This frame's main state.
    main_state: MainState,
    /// Last frame's body pose before the head turned.
    committed: Pose,
    /// The body's pose.
    pose: Pose,
    /// The first-person arms' pose.
    arm_pose: Pose,
    /// Last frame's first-person arm pose.
    arm_committed: Pose,
    /// Each hand's stroke last frame, to see a new one start.
    strokes: [Option<f32>; 2],
}

impl Animator {
    /// An animator for `pack`, its random source seeded with `seed`.
    #[must_use]
    pub fn new(pack: Arc<Pack>, seed: u64) -> Self {
        let hand = |side| HandAnimations::builder().side(side).build();
        Self::builder()
            .vars(Variables::new(&pack.layout))
            .arm_vars(Variables::new(&pack.layout))
            .rng(fastrand::Rng::with_seed(seed))
            .pre_parallel(Parallel::all(
                &pack.animations,
                "pre_parallel",
                false,
            ))
            .mains(
                MainState::ALL
                    .into_iter()
                    .filter_map(|state| {
                        let set = &pack.animations;
                        set.get_key_value(state.name())
                            .or_else(|| {
                                set.get_key_value(MainState::Idle.name())
                            })
                            .map(|found| (state, Found::from(found)))
                    })
                    .collect(),
            )
            .main(Layer::new(BLEND_IN, false, true))
            .extra(Layer::new(BLEND_IN, false, false))
            .hands([hand(Side::Main), hand(Side::Off)])
            .holds([
                Layer::new(BLEND_IN, false, false),
                Layer::new(BLEND_IN, false, false),
            ])
            .swing(Layer::new(0., false, false))
            .use_main(Layer::new(BLEND_IN, false, true))
            .parallel(Parallel::all(&pack.animations, "parallel", true))
            .arm_parallel(Parallel::all(&pack.arm_animations, "parallel", true))
            .head(pack.main.skeleton.head_group())
            .main_state(MainState::Idle)
            .committed(Pose::default())
            .pose(Pose::default())
            .arm_pose(Pose::default())
            .arm_committed(Pose::default())
            .strokes([None; 2])
            .pack(pack)
            .build()
    }

    /// This frame's main state.
    #[must_use]
    pub fn main_state(&self) -> MainState {
        self.main_state
    }

    /// The body's pose after the last update.
    #[must_use]
    pub fn pose(&self) -> &Pose {
        &self.pose
    }

    /// The first-person arms' pose after the last update; `None` without an arm model.
    #[must_use]
    pub fn arm_pose(&self) -> Option<&Pose> {
        self.pack.arm.as_ref().map(|_| &self.arm_pose)
    }

    /// Plays the extra animation `name` in place of the main animation, from its start;
    /// false if the model has no such animation.
    pub fn play_extra(&mut self, name: &str) -> bool {
        let Some((name, animation)) = self.pack.animations.get_key_value(name)
        else {
            return false;
        };
        self.extra.start(name, animation, &self.committed);
        true
    }

    /// Stops the extra animation, fading back to the main one.
    pub fn stop_extra(&mut self) {
        self.extra.stop();
    }

    /// Shows texture `name` to the animations as `ysm.texture_name`.
    pub fn set_texture(&mut self, name: &str) {
        self.texture = Arc::from(name);
    }

    /// The name of the texture the animations see.
    #[must_use]
    pub fn texture(&self) -> &str {
        &self.texture
    }

    /// The extra animation playing, if any.
    #[must_use]
    pub fn extra_playing(&self) -> Option<&str> {
        self.extra.current()
    }

    /// The model variable `name` (such as `v.size`, any case); `None` if no program of the
    /// model uses it.
    #[must_use]
    pub fn variable(&self, name: &str) -> Option<f32> {
        self.pack
            .layout
            .find(name)
            .map(|slot| self.vars.number(slot))
    }

    /// Sets the model variable `name` for the body and the arms; ignored if no program of
    /// the model uses it.
    pub fn set_variable(&mut self, name: &str, value: f32) {
        if let Some(slot) = self.pack.layout.find(name) {
            self.vars.set_number(slot, value);
            self.arm_vars.set_number(slot, value);
        }
    }

    /// Runs `program`, compiled against the model's variable layout, on the body's and
    /// the arms' variables, as a config option does.
    pub fn run(&mut self, program: &Program) {
        let state = EntityState::default();
        for vars in [&mut self.vars, &mut self.arm_vars] {
            let mut env = Env::builder()
                .vars(vars)
                .state(&state)
                .main(self.main_state)
                .anim_time(0.)
                .rng(&mut self.rng)
                .legacy_division(self.pack.properties.legacy)
                .texture(&self.texture)
                .build();
            program.eval(&mut env);
        }
    }

    /// Runs the body's controllers for one frame and turns the head to the view.
    pub fn update(&mut self, input: &FrameInput<'_>) -> &Pose {
        let state = input.state;
        let main_state = state.main_state();
        self.main_state = main_state;
        let moving = state.ground_speed > EXTRA_INTERRUPT_SPEED
            || state.jumping
            || !state.on_ground
            || state.swimming;
        if moving && !input.extra_locked {
            self.extra.stop();
        }
        let extra = self.extra.current().is_some();
        let set = &self.pack.animations;
        let hands = [input.main_hand, input.off_hand];
        for (animations, hand) in self.hands.iter_mut().zip(hands) {
            animations.resolve(set, hand);
        }
        let strokes = hands.map(|hand| hand.stroke);
        // A stroke that appears, or goes back to an earlier phase, has just started.
        let starts = |before: Option<f32>, now: Option<f32>| match (before, now)
        {
            (None, Some(_)) => true,
            (Some(before), Some(now)) => now < before,
            _ => false,
        };
        let ([main_before, off_before], [main_now, off_now]) =
            (self.strokes, strokes);
        let (main_restart, off_restart) =
            (starts(main_before, main_now), starts(off_before, off_now));
        self.strokes = strokes;
        self.vars.begin(input.dt);
        let mut env = Env::builder()
            .vars(&mut self.vars)
            .state(input.state)
            .main(main_state)
            .anim_time(0.)
            .rng(&mut self.rng)
            .legacy_division(self.pack.properties.legacy)
            .texture(&self.texture)
            .bones(BoneView {
                skeleton: &self.pack.main.skeleton,
                pose: &self.committed,
            })
            .build();
        let mut frame = Frame {
            env: &mut env,
            dt: input.dt,
            committed: &self.committed,
        };
        let work = &mut self.pose;
        work.reset(self.pack.main.skeleton.bones.len());
        Parallel::tick_all(&mut self.pre_parallel, &mut frame, work);
        let main = self
            .mains
            .iter()
            .find(|(state, _)| *state == main_state)
            .map(|(_, found)| found.parts());
        // An extra animation pauses the main one; once it ends the main one carries on.
        self.main
            .tick(Want::found(main, false), extra, &mut frame, work);
        self.extra.tick(Want::Keep, false, &mut frame, work);
        // The off hand holds first, so the main hand's hold wins shared bones.
        for i in [1, 0] {
            let (Some(layer), Some(animations), Some(hand)) =
                (self.holds.get_mut(i), self.hands.get(i), hands.get(i))
            else {
                continue;
            };
            let found = animations.hold.as_ref().map(Found::parts);
            let paused = hand.stroke.is_some() || hand.using;
            layer.tick(Want::found(found, false), paused, &mut frame, work);
        }
        // The hand that started a stroke this frame picks the swing; the main hand wins ties.
        let [main_hand, off_hand] = &self.hands;
        let swing = if main_restart {
            Want::found(main_hand.swing.as_ref().map(Found::parts), true)
        } else if off_restart {
            Want::found(off_hand.swing.as_ref().map(Found::parts), true)
        } else {
            Want::Keep
        };
        self.swing.tick(swing, false, &mut frame, work);
        let using = input
            .main_hand
            .using
            .then(|| main_hand.using.as_ref().map(Found::parts))
            .flatten();
        self.use_main
            .tick(Want::found(using, false), false, &mut frame, work);
        Parallel::tick_all(&mut self.parallel, &mut frame, work);
        self.committed.clone_from(work);
        let pitch = input.state.head_pitch.to_radians();
        let yaw = input
            .state
            .head_yaw
            .clamp(-MAX_HEAD_YAW, MAX_HEAD_YAW)
            .to_radians();
        for &bone in &self.head {
            if let Some(pose) = work.0.get_mut(usize::from(bone)) {
                pose.rotation.x += pitch;
                pose.rotation.y += yaw;
            }
        }
        &self.pose
    }

    /// Runs the first-person arms' parallel layers for one frame; `None` without an arm
    /// model.
    pub fn update_arm(&mut self, input: &FrameInput<'_>) -> Option<&Pose> {
        let arm = self.pack.arm.as_ref()?;
        let bones = arm.skeleton.bones.len();
        self.arm_vars.begin(input.dt);
        self.arm_committed.clone_from(&self.arm_pose);
        let mut env = Env::builder()
            .vars(&mut self.arm_vars)
            .state(input.state)
            .main(self.main_state)
            .anim_time(0.)
            .rng(&mut self.rng)
            .legacy_division(self.pack.properties.legacy)
            .texture(&self.texture)
            .bones(BoneView {
                skeleton: &arm.skeleton,
                pose: &self.arm_committed,
            })
            .build();
        let mut frame = Frame {
            env: &mut env,
            dt: input.dt,
            committed: &self.arm_committed,
        };
        self.arm_pose.reset(bones);
        Parallel::tick_all(
            &mut self.arm_parallel,
            &mut frame,
            &mut self.arm_pose,
        );
        Some(&self.arm_pose)
    }
}
