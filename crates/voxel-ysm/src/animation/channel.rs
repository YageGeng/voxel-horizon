//! One animated property of a bone: keyframes and how to sample between them.

use std::sync::Arc;

use glam::Vec3;

use crate::frame::YsmFrame;
use crate::molang::{Env, Program};

/// One axis of a keyframe value: a number, or Molang evaluated when sampled.
#[derive(Clone, Debug)]
pub enum Scalar {
    /// A number.
    Const(f32),
    /// An expression.
    Expr(Arc<Program>),
}

impl Scalar {
    /// The value now.
    pub(crate) fn value(&self, env: &mut Env<'_>) -> f32 {
        match self {
            Self::Const(n) => *n,
            Self::Expr(program) => program.eval(env),
        }
    }
}

/// Which property a channel animates, deciding how authored values convert.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Property {
    /// Degrees in; radians with X and Y negated out.
    Rotation,
    /// Pixels in; blocks with X negated out.
    Position,
    /// A factor per axis, unchanged.
    Scale,
}

impl Property {
    /// Converts an authored value to YSM's frame.
    fn convert(self, value: Vec3) -> Vec3 {
        match self {
            Self::Rotation => value.bedrock_rotation(),
            Self::Position => value.bedrock_point(),
            Self::Scale => value,
        }
    }
}

/// One keyframe.
#[derive(Clone, Debug, typed_builder::TypedBuilder)]
pub struct Keyframe {
    /// Seconds from the start.
    pub time: f32,
    /// The value the segment before ends on.
    pub pre: [Scalar; 3],
    /// The value the segment after starts from.
    pub post: [Scalar; 3],
    /// Whether segments touching this key use Catmull–Rom.
    pub catmull: bool,
}

/// A property's keyframes in time order.
#[derive(Clone, Debug)]
pub struct Channel {
    /// What the values mean.
    pub property: Property,
    /// The keys, sorted by time.
    pub keys: Vec<Keyframe>,
}

impl Channel {
    /// The value at `t` seconds, converted to YSM's frame. Before the first key it holds the
    /// first `pre`; on a key and after the last it holds that key's `post`.
    pub fn sample(&self, t: f32, env: &mut Env<'_>) -> Vec3 {
        let value = |scalars: &[Scalar; 3], env: &mut Env<'_>| {
            Vec3::new(
                scalars[0].value(env),
                scalars[1].value(env),
                scalars[2].value(env),
            )
        };
        // The first key after `t`: the segment ending on it holds `t`.
        let next = self.keys.partition_point(|key| key.time <= t);
        let raw = match next {
            0 => self
                .keys
                .first()
                .map_or(Vec3::ZERO, |key| value(&key.pre, env)),
            i if i == self.keys.len() => self
                .keys
                .last()
                .map_or(Vec3::ZERO, |key| value(&key.post, env)),
            i => self.segment(i, t, env, value),
        };
        self.property.convert(raw)
    }

    /// The value at `t` in the segment ending on key `i` (`i ≥ 1`).
    fn segment(
        &self,
        i: usize,
        t: f32,
        env: &mut Env<'_>,
        value: impl Fn(&[Scalar; 3], &mut Env<'_>) -> Vec3,
    ) -> Vec3 {
        let key =
            |j: usize| self.keys.get(j.min(self.keys.len().saturating_sub(1)));
        let (Some(from), Some(to)) = (key(i - 1), key(i)) else {
            return Vec3::ZERO;
        };
        let span = to.time - from.time;
        let alpha = if span > 0. {
            (t - from.time) / span
        } else {
            1.
        };
        let p1 = value(&from.post, env);
        let p2 = value(&to.pre, env);
        if !(from.catmull || to.catmull) {
            return p1.lerp(p2, alpha);
        }
        // Control points beyond the ends repeat the ends.
        let p0 = key(i.saturating_sub(2)).map_or(p1, |k| value(&k.post, env));
        let p3 = key(i + 1).map_or(p2, |k| value(&k.pre, env));
        // Uniform Catmull–Rom between `p1` and `p2`.
        let (t, t2, t3) = (alpha, alpha * alpha, alpha * alpha * alpha);
        0.5 * (2. * p1
            + (p2 - p0) * t
            + (2. * p0 - 5. * p1 + 4. * p2 - p3) * t2
            + (3. * p1 - p0 - 3. * p2 + p3) * t3)
    }
}
