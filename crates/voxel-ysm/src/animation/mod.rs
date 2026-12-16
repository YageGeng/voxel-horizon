//! Bedrock animations (format 1.8.0) as YSM plays them: keyframes sampled in seconds, Molang
//! values evaluated when sampled, and timeline programs run as time passes their keys.

mod channel;
mod file;
// Strict model-only clips never invoke player scripts or sound timelines.
mod numeric;
pub use numeric::NumericClips;
mod parse;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use typed_builder::TypedBuilder;

use crate::molang::{MolangError, Program, VariableLayout};
pub use channel::{Channel, Keyframe, Property, Scalar};

/// What happens past an animation's end.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LoopMode {
    /// Plays once and finishes.
    #[default]
    Once,
    /// Starts over.
    Loop,
    /// Stays on the last frame.
    Hold,
}

/// The channels of one bone.
#[derive(Clone, Debug, TypedBuilder)]
pub struct BoneTrack {
    /// The bone's index in the skeleton.
    pub bone: u16,
    /// Rotation offset from the rest pose.
    #[builder(default)]
    pub rotation: Option<Channel>,
    /// Position offset.
    #[builder(default)]
    pub position: Option<Channel>,
    /// Scale factor.
    #[builder(default)]
    pub scale: Option<Channel>,
}

/// One animation.
#[derive(Clone, Debug, TypedBuilder)]
pub struct Animation {
    /// Length in seconds; infinite when it has no end.
    pub length: f32,
    /// What happens past the end.
    pub mode: LoopMode,
    /// Per-bone channels.
    pub tracks: Vec<BoneTrack>,
    /// Programs run when playback passes their time, in time order.
    pub timeline: Vec<(f32, Arc<Program>)>,
    /// How much of its pose it gives, each frame: rotation and position scaled by it, scale
    /// moved from 1 toward its own by it; all of it without one.
    #[builder(default)]
    pub blend_weight: Option<Scalar>,
}

impl LoopMode {
    /// Whether an animation of `length` seconds wraps around in this mode.
    #[must_use]
    pub fn wraps(self, length: f32) -> bool {
        self == Self::Loop && length.is_finite() && length > 0.
    }

    /// The time to sample after playing an animation of `length` seconds for `t`.
    #[must_use]
    pub fn local_time(self, length: f32, t: f32) -> f32 {
        if self.wraps(length) {
            t % length
        } else if self == Self::Loop {
            t
        } else {
            t.min(length)
        }
    }

    /// Whether an animation of `length` seconds is over after `t` (only play-once ends).
    #[must_use]
    pub fn finished(self, length: f32, t: f32) -> bool {
        self == Self::Once && t >= length
    }
}

/// An expression that failed to compile and now reads 0.
#[derive(Clone, Debug)]
pub struct BadExpression {
    /// `"<file> <animation> <bone> <channel> <time>"`, or `timeline` in place of bone and
    /// channel.
    pub location: String,
    /// Why.
    pub error: MolangError,
}

/// Where compiled programs record their variables and problems.
#[derive(TypedBuilder)]
pub struct CompileCtx<'a> {
    /// Entity variable slots, shared by the whole model.
    pub layout: &'a mut VariableLayout,
    /// Builtin names nothing answers.
    pub unknown: &'a mut BTreeSet<String>,
    /// Expressions that failed to compile.
    pub bad: &'a mut Vec<BadExpression>,
    /// Whether a timeline key's lines run as one program.
    pub merge_multiline: bool,
    /// The file being read, for reports.
    pub file: &'a str,
}

/// An animation file that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum AnimationError {
    /// Not JSON.
    #[error("invalid animation JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// JSON without an `animations` object.
    #[error("no `animations` object")]
    NoAnimations,
}

/// Animations by name.
#[derive(Clone, Debug, Default)]
pub struct AnimationSet(HashMap<String, Arc<Animation>>);

impl AnimationSet {
    /// The animation called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Arc<Animation>> {
        self.0.get(name)
    }

    /// The animation called `name` with the set's own copy of the name.
    #[must_use]
    pub fn get_key_value(&self, name: &str) -> Option<(&str, &Arc<Animation>)> {
        self.0.get_key_value(name).map(|(k, v)| (k.as_str(), v))
    }

    /// Whether an animation called `name` exists.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// Adds `other`'s animations; same names take `other`'s.
    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    /// Adds those of `other`'s animations whose names this set lacks.
    pub fn fill(&mut self, other: Self) {
        for (name, animation) in other.0 {
            self.0.entry(name).or_insert(animation);
        }
    }

    /// The names of all animations.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}
