//! The slots of YSM's player controller chain, in the order they run, and the controllers
//! YSM drives them with when the model gives none.

use std::sync::Arc;

use typed_builder::TypedBuilder;

use super::bedrock::{BedrockRun, Outcome};
use super::coded::{CodedFrame, CodedRun};
use super::layer::{Frame, Layer, Transition, Want};
use super::select::{Found, HandAnimations, HandInput, Side};
use super::table::BedrockController;
use crate::animation::{Animation, AnimationSet};
use crate::pose::Pose;

/// A slot's place in the chain; slots run in this order, later ones writing over earlier
/// ones.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Group {
    /// `pre_parallel_*`.
    PreParallel,
    /// `pre_main_*`.
    PreMain,
    /// The main state's animation.
    Main,
    /// `post_main_*`.
    PostMain,
    /// `pre_hold_*`.
    PreHold,
    /// The off hand's hold.
    HoldOffhand,
    /// The main hand's hold.
    HoldMainhand,
    /// `post_hold_*`.
    PostHold,
    /// `pre_swing_*`.
    PreSwing,
    /// Either hand's swing.
    Swing,
    /// `post_swing_*`.
    PostSwing,
    /// `pre_use_*`.
    PreUse,
    /// The main hand's use.
    Use,
    /// `post_use_*`.
    PostUse,
    /// `parallel_*`.
    Parallel,
}

/// Groups any number of slots may join, by the name their controllers start with.
const GROUPS: [(&str, Group); 8] = [
    ("pre_main", Group::PreMain),
    ("post_main", Group::PostMain),
    ("pre_hold", Group::PreHold),
    ("post_hold", Group::PostHold),
    ("pre_swing", Group::PreSwing),
    ("post_swing", Group::PostSwing),
    ("pre_use", Group::PreUse),
    ("post_use", Group::PostUse),
];

/// Slots that always exist, by their controller's name.
const FIXED: [(&str, Group); 5] = [
    ("main", Group::Main),
    ("hold_mainhand", Group::HoldMainhand),
    ("hold_offhand", Group::HoldOffhand),
    ("swing", Group::Swing),
    ("use", Group::Use),
];

/// Which slot a controller drives: its group and its name without `player.`. Keys sort in
/// the order the slots run.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SlotKey {
    /// The group.
    pub group: Group,
    /// The name, such as `post_main_car_hood` or `parallel_5`.
    pub name: String,
}

impl SlotKey {
    /// The slot a controller called `controller` drives, matched exactly as YSM does;
    /// `None` for names no slot takes (`#player.post_main2`, `player.post_main.sub`).
    #[must_use]
    pub fn parse(controller: &str) -> Option<Self> {
        let name = controller.strip_prefix("player.")?;
        let suffixed = |prefix: &str| {
            name.strip_prefix(prefix).is_some_and(|rest| {
                rest.is_empty()
                    || rest
                        .strip_prefix('_')
                        .is_some_and(|tail| !tail.is_empty())
            })
        };
        let with_tail = |prefix: &str| {
            name.strip_prefix(prefix)
                .is_some_and(|tail| !tail.is_empty())
        };
        let group = FIXED
            .iter()
            .find(|(fixed, _)| *fixed == name)
            .or_else(|| GROUPS.iter().find(|(prefix, _)| suffixed(prefix)))
            .map(|(_, group)| *group)
            .or_else(|| {
                with_tail("pre_parallel_").then_some(Group::PreParallel)
            })
            .or_else(|| with_tail("parallel_").then_some(Group::Parallel))?;
        Some(Self {
            group,
            name: name.to_owned(),
        })
    }

    /// The slot a controller function for event `event` (such as `player_ctrl_pre_main`)
    /// drives: the event names its controller with `.` spelled `_ctrl_`.
    #[must_use]
    pub fn of_event(event: &str) -> Option<Self> {
        Self::parse(&event.replacen("_ctrl_", ".", 1))
    }

    /// The key of a fixed slot.
    pub(super) fn fixed(group: Group) -> Self {
        let name = FIXED
            .iter()
            .find(|(_, fixed)| *fixed == group)
            .map_or("", |(name, _)| name);
        Self {
            group,
            name: name.to_owned(),
        }
    }
}

/// What YSM plays in a slot no controller of the model drives.
pub(super) enum Builtin {
    /// The main state's animation, paused under the roulette's extra animation.
    Main,
    /// A hand's hold, paused while the hand swings or uses.
    Hold(Side),
    /// The swing a hand just started.
    Swing,
    /// The main hand's use.
    Use,
    /// One animation, always: a `parallelN` or `pre_parallelN` animation.
    Parallel(Found),
}

/// What the slots' controllers choose from this frame.
#[derive(TypedBuilder)]
pub(super) struct Choice<'c> {
    /// The main state's animation.
    #[builder(default)]
    pub main: Option<(&'c str, &'c Arc<Animation>)>,
    /// Whether the roulette's extra animation stands in for the main one.
    #[builder(default)]
    pub extra: bool,
    /// Each hand's animations (main, off).
    pub hands: &'c [HandAnimations; 2],
    /// What each hand holds and does (main, off).
    pub inputs: [&'c HandInput; 2],
    /// The swing to start, if a hand started one this frame.
    #[builder(default)]
    pub swing: Option<Option<(&'c str, &'c Arc<Animation>)>>,
    /// The use animation, while the main hand uses its item.
    #[builder(default)]
    pub using: Option<(&'c str, &'c Arc<Animation>)>,
    /// Every Bedrock controller of the model, which child states run.
    pub controllers: &'c [Arc<BedrockController>],
    /// The model's animations, which controller functions name.
    pub animations: &'c AnimationSet,
}

/// One slot of the chain and what plays in it.
#[derive(TypedBuilder)]
pub(super) struct Slot {
    /// Which slot.
    pub key: SlotKey,
    /// What plays when no controller of the model drives it; `None` for a group slot,
    /// which then plays nothing.
    #[builder(default)]
    pub builtin: Option<Builtin>,
    /// What the built-in controller or the function plays.
    pub layer: Layer,
    /// The model's Bedrock controller of this slot, which wins over the rest.
    #[builder(default)]
    pub bedrock: Option<BedrockRun>,
    /// The model's controller function of this slot, which wins over the built-in one.
    #[builder(default)]
    pub coded: Option<CodedRun>,
}

impl Slot {
    /// A slot only the model drives: its layer never plays, as it has no built-in one.
    pub(super) fn bare(key: SlotKey) -> Self {
        Self::builder()
            .key(key)
            .layer(Layer::new(Transition::Instant, false, false))
            .build()
    }

    /// Runs the slot for one frame over `work`: the model's Bedrock controller, unless it
    /// hands the slot on, else the built-in controller.
    pub(super) fn tick(
        &mut self,
        choice: &Choice<'_>,
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
    ) {
        // The roulette's extra animation stands in for the whole main slot, whatever
        // drives it: the built-in main pauses under it, and controllers wait.
        if choice.extra && self.key.group == Group::Main {
            self.builtin(choice, None, frame, work);
            return;
        }
        // Without a Bedrock controller the slot is handed on at once.
        let outcome =
            self.bedrock.as_mut().map_or(Outcome::Builtin(None), |run| {
                run.settle(choice.controllers, 0, frame)
            });
        match outcome {
            // What else drives the slot gives its bones back before the controller plays.
            Outcome::Played => {
                self.layer.tick(Want::Stop, false, frame, work, None);
                if let Some(run) = &mut self.coded {
                    run.stop(frame, work);
                }
            },
            Outcome::Builtin(transition) => {
                let coded = self.coded.as_mut().is_some_and(|run| {
                    run.tick(
                        CodedFrame::builder()
                            .animations(choice.animations)
                            .transition(transition.as_ref())
                            .frame(frame)
                            .build(),
                        work,
                    )
                });
                if coded {
                    self.layer.tick(Want::Stop, false, frame, work, None);
                } else {
                    self.builtin(choice, transition.as_ref(), frame, work);
                }
            },
        }
        if let Some(run) = &mut self.bedrock {
            run.play(0, frame, work);
        }
    }

    /// Runs the built-in controller for one frame over `work`, a new animation blending in
    /// by `transition` when given.
    fn builtin(
        &mut self,
        choice: &Choice<'_>,
        transition: Option<&Transition>,
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
    ) {
        let Some(builtin) = &self.builtin else {
            self.layer.tick(Want::Stop, false, frame, work, None);
            return;
        };
        let (want, paused) = match builtin {
            Builtin::Main => (Want::found(choice.main, false), choice.extra),
            Builtin::Hold(side) => {
                let hold =
                    side.of(choice.hands).hold.as_ref().map(Found::parts);
                let hand = side.of(&choice.inputs);
                (
                    Want::found(hold, false),
                    hand.stroke.is_some() || hand.using,
                )
            },
            Builtin::Swing => (
                choice
                    .swing
                    .map_or(Want::Keep, |swing| Want::found(swing, true)),
                false,
            ),
            Builtin::Use => (Want::found(choice.using, false), false),
            Builtin::Parallel(found) => {
                (Want::found(Some(found.parts()), false), false)
            },
        };
        self.layer
            .tick(want.blending(transition), paused, frame, work, None);
    }
}
