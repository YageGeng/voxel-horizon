//! YSM's built-in controller chain for players: pre-parallel layers, the main state, each
//! hand's hold, the swing, the use and parallel layers, then the head turns to the view.

mod bedrock;
mod coded;
mod file;
mod layer;
mod select;
pub mod slot;
mod table;

use std::collections::BTreeMap;
use std::sync::Arc;

use typed_builder::TypedBuilder;

use crate::animation::AnimationSet;
use crate::molang::{BoneView, Env, Program, Variables};
use crate::pack::Pack;
use crate::pose::Pose;
use crate::{EntityState, MainState};
use bedrock::BedrockRun;
use coded::CodedRun;
use layer::{Frame, Layer, Transition, Want};
pub use select::HandInput;
use select::{Found, HandAnimations, Side};
use slot::{Builtin, Choice, Group, Slot, SlotKey};
pub(crate) use table::TableReader;
pub use table::{BedrockController, ControllerSlot, Controllers, PlayerEvents};

/// How the main, hold and use controllers blend a new animation in: over a tenth of a
/// second.
const BLEND: Transition = Transition::Linear(0.1);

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
    /// Simulation seconds advanced by this frame.
    pub dt: f32,
    /// Real seconds between rendered frames. Headless callers may use their frame step.
    #[builder(default = *dt)]
    pub render_dt: f32,
    /// Whether moving leaves the roulette's extra animation playing.
    #[builder(default)]
    pub extra_locked: bool,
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
    /// Lifecycle handlers start on the first body update, after saved settings are restored.
    #[builder(default)]
    initialized: bool,
    /// Local sounds started outside an animation live with this wearer.
    #[builder(default)]
    event_sound_owner: Option<Arc<()>>,
    /// Last measured render interval, also available to roulette scripts between updates.
    #[builder(default)]
    render_dt: f32,
    /// Ordered playback requests, enabled only for a host that drains them.
    #[builder(default)]
    sounds: Option<Vec<crate::sound::SoundEvent>>,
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
    /// The body's slots, in the order they run.
    slots: Vec<Slot>,
    /// The animation of each main state: its own, else `idle`.
    mains: Vec<(MainState, Found)>,
    /// The roulette's extra animation, which stands in for the main slot's.
    extra: Layer,
    /// Distinguishes consecutive roulette selections of the same clip.
    #[builder(default)]
    extra_generation: u64,
    /// Each hand's animations (main, off).
    hands: [HandAnimations; 2],
    /// Whether first-person layers currently own audible playback contexts.
    #[builder(default)]
    arm_sounds_active: bool,
    /// The first-person arms' `parallel` slots.
    arm_slots: Vec<Slot>,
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
            .slots(Self::slots(&pack))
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
            .extra(Layer::new(BLEND, false, false))
            .hands([hand(Side::Main), hand(Side::Off)])
            .arm_slots(Self::parallel_slots(
                &pack.arm_animations,
                Group::Parallel,
            ))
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

    /// The body's slots in the order they run: YSM's own, and those the model's
    /// controllers drive, which take over the built-in ones of the same name.
    fn slots(pack: &Pack) -> Vec<Slot> {
        let mut slots: BTreeMap<SlotKey, Slot> =
            Self::builtin_slots(&pack.animations)
                .into_iter()
                .map(|slot| (slot.key.clone(), slot))
                .collect();
        for controller in &pack.controllers.slots {
            let slot = slots
                .entry(controller.key.clone())
                .or_insert_with(|| Slot::bare(controller.key.clone()));
            slot.bedrock = controller
                .bedrock
                .as_ref()
                .map(|bedrock| BedrockRun::new(Arc::clone(bedrock)));
            slot.coded = controller
                .coded
                .as_ref()
                .map(|program| CodedRun::new(Arc::clone(program)));
        }
        slots.into_values().collect()
    }

    /// The slots YSM drives itself, in the order they run: `pre_parallelN` animations,
    /// main, each hand's hold (off hand first, so the main hand wins shared bones), swing,
    /// use, and `parallelN` animations.
    fn builtin_slots(set: &AnimationSet) -> Vec<Slot> {
        let fixed = |group, builtin, transition, force_loop| {
            Slot::builder()
                .key(SlotKey::fixed(group))
                .builtin(Some(builtin))
                .layer(Layer::new(transition, false, force_loop))
                .build()
        };
        let mut slots = Self::parallel_slots(set, Group::PreParallel);
        slots.extend([
            fixed(Group::Main, Builtin::Main, BLEND, true),
            fixed(Group::HoldOffhand, Builtin::Hold(Side::Off), BLEND, false),
            fixed(Group::HoldMainhand, Builtin::Hold(Side::Main), BLEND, false),
            fixed(Group::Swing, Builtin::Swing, Transition::Instant, false),
            fixed(Group::Use, Builtin::Use, BLEND, true),
        ]);
        slots.extend(Self::parallel_slots(set, Group::Parallel));
        slots
    }

    /// A slot for each animation `<prefix>0`..`<prefix>7` of `set` that has something to
    /// play, where the prefix is `parallel` or `pre_parallel` by `group`; only `parallel`
    /// adds its rotation to the slots before it.
    fn parallel_slots(set: &AnimationSet, group: Group) -> Vec<Slot> {
        let prefix = if group == Group::Parallel {
            "parallel"
        } else {
            "pre_parallel"
        };
        (0..8)
            .filter_map(|n| {
                let found = set.get_key_value(&format!("{prefix}{n}"))?;
                let (_, animation) = found;
                (!animation.tracks.is_empty() || !animation.timeline.is_empty())
                    .then(|| {
                        Slot::builder()
                            .key(SlotKey {
                                group,
                                name: format!("{prefix}_{n}"),
                            })
                            .builtin(Some(Builtin::Parallel(Found::from(
                                found,
                            ))))
                            .layer(Layer::new(
                                Transition::Instant,
                                group == Group::Parallel,
                                false,
                            ))
                            .build()
                    })
            })
            .collect()
    }

    /// Enables sound delivery for this avatar, including subsequent roulette programs.
    pub fn enable_sounds(&mut self) {
        self.sounds.get_or_insert_with(Vec::new);
    }

    /// Drains requests in evaluation order while retaining the frame buffer's capacity.
    pub fn drain_sounds(
        &mut self,
    ) -> impl Iterator<Item = crate::sound::SoundEvent> + '_ {
        self.sounds.iter_mut().flat_map(|events| events.drain(..))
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
        self.extra_generation = self.extra_generation.wrapping_add(1);
        self.extra.start(name, animation, &self.committed, None);
        true
    }

    /// Identifies a restart even if the selected animation name is unchanged.
    pub fn extra_generation(&self) -> u64 {
        self.extra_generation
    }

    /// Catches up a remote roulette clip without emitting historical sounds.
    pub fn play_extra_at(&mut self, name: &str, seconds: f32) {
        if self.play_extra(name) {
            self.extra.seek(seconds);
        }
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
        // Config scripts also update each pose's private variables. Both evaluations start
        // with the same roaming inputs; only the body's evaluation commits shared writes.
        self.arm_vars
            .snapshot_roaming(&self.vars, &self.pack.layout);
        for (i, vars) in
            [&mut self.vars, &mut self.arm_vars].into_iter().enumerate()
        {
            let mut env = Env::builder()
                .sounds(if i == 0 { self.sounds.as_mut() } else { None })
                .vars(vars)
                .state(&state)
                .render_dt(self.render_dt)
                .main(self.main_state)
                .anim_time(0.)
                .rng(&mut self.rng)
                .legacy_division(self.pack.properties.legacy)
                .texture(&self.texture)
                .build();
            program.eval(&mut env);
        }
    }

    /// Samples the worn player's body and, in first person, the arms exactly once for this frame.
    pub fn update_player(&mut self, input: &FrameInput<'_>) -> &Pose {
        self.update_frame(
            input,
            input.state.first_person && self.pack.arm.is_some(),
        )
    }

    /// Runs the player's lifecycle events and body controllers, then turns the head to the view.
    pub fn update(&mut self, input: &FrameInput<'_>) -> &Pose {
        self.update_frame(input, false)
    }

    /// Runs player events, samples the authoritative body, then lets visible arms read its writes.
    fn update_frame(
        &mut self,
        input: &FrameInput<'_>,
        sample_arms: bool,
    ) -> &Pose {
        self.render_dt = input.render_dt;
        let state = input.state;
        if !state.first_person && self.arm_sounds_active {
            for slot in &mut self.arm_slots {
                slot.layer.release_sounds();
            }
            self.arm_sounds_active = false;
        }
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
            .sounds(self.sounds.as_mut())
            .vars(&mut self.vars)
            .state(input.state)
            .render_dt(input.render_dt)
            .main(main_state)
            .anim_time(0.)
            .rng(&mut self.rng)
            .legacy_division(self.pack.properties.legacy)
            .texture(&self.texture)
            .bones(BoneView {
                skeleton: &self.pack.main.skeleton,
                pose: &self.committed,
            })
            .hands([input.main_hand, input.off_hand])
            .build();
        env.ctrl.extra_playing = extra;
        self.pack.controllers.events.run(
            &mut env,
            !self.initialized,
            &mut self.event_sound_owner,
        );
        self.initialized = true;
        let body_start = env.sounds.as_ref().map_or(0, |queue| queue.len());
        let mut frame = Frame {
            env: &mut env,
            dt: input.dt,
            committed: &self.committed,
        };
        let work = &mut self.pose;
        work.reset(self.pack.main.skeleton.bones.len());
        let main = self
            .mains
            .iter()
            .find(|(state, _)| *state == main_state)
            .map(|(_, found)| found.parts());
        // The hand that started a stroke this frame picks the swing; the main hand wins ties.
        let [main_hand, off_hand] = &self.hands;
        let swing = if main_restart {
            Some(main_hand.swing.as_ref().map(Found::parts))
        } else if off_restart {
            Some(off_hand.swing.as_ref().map(Found::parts))
        } else {
            None
        };
        let using = input
            .main_hand
            .using
            .then(|| main_hand.using.as_ref().map(Found::parts))
            .flatten();
        let choice = Choice::builder()
            .main(main)
            .extra(extra)
            .hands(&self.hands)
            .inputs(hands)
            .swing(swing)
            .using(using)
            .controllers(&self.pack.controllers.all)
            .animations(&self.pack.animations)
            .build();
        for slot in &mut self.slots {
            slot.tick(&choice, &mut frame, work);
            // An extra animation pauses the main one; once it ends the main one carries on.
            if slot.key.group == Group::Main {
                self.extra.tick(Want::Keep, false, &mut frame, work, None);
            }
        }
        // Keep both pose buffers allocated across frames.
        self.committed.0.clone_from(&work.0);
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
        if sample_arms {
            let body_count = self
                .sounds
                .as_ref()
                .map_or(0, |queue| queue.len() - body_start);
            self.update_arm(input);
            // Audio has an established first-person priority: pending and lifecycle requests,
            // then arm requests, then body requests. Keep order within each group.
            if let Some(batch) = self
                .sounds
                .as_mut()
                .and_then(|queue| queue.get_mut(body_start..))
            {
                batch.rotate_left(body_count);
            }
        }
        &self.pose
    }

    /// Runs the first-person arms' parallel layers for one frame; `None` without an arm
    /// model.
    pub fn update_arm(&mut self, input: &FrameInput<'_>) -> Option<&Pose> {
        let arm = self.pack.arm.as_ref()?;
        self.render_dt = input.render_dt;
        self.arm_sounds_active = self.sounds.is_some();
        let bones = arm.skeleton.bones.len();
        self.arm_vars.begin(input.dt);
        self.arm_committed.0.clone_from(&self.arm_pose.0);
        let mut env = Env::builder()
            .sounds(self.sounds.as_mut())
            .vars(&mut self.arm_vars)
            .roaming_vars(&mut self.vars)
            .state(input.state)
            .render_dt(input.render_dt)
            .main(self.main_state)
            .anim_time(0.)
            .rng(&mut self.rng)
            .legacy_division(self.pack.properties.legacy)
            .texture(&self.texture)
            .bones(BoneView {
                skeleton: &arm.skeleton,
                pose: &self.arm_committed,
            })
            .hands([input.main_hand, input.off_hand])
            .build();
        let mut frame = Frame {
            env: &mut env,
            dt: input.dt,
            committed: &self.arm_committed,
        };
        self.arm_pose.reset(bones);
        let choice = Choice::builder()
            .hands(&self.hands)
            .inputs([input.main_hand, input.off_hand])
            .controllers(&[])
            .animations(&self.pack.arm_animations)
            .build();
        for slot in &mut self.arm_slots {
            slot.tick(&choice, &mut frame, &mut self.arm_pose);
        }
        Some(&self.arm_pose)
    }
}
