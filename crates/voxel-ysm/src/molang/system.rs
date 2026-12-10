//! `ysm.first_order` and `ysm.second_order`: named dynamic systems whose output follows their
//! input with inertia, advanced once per frame.

use std::f32::consts::{PI, TAU};

use typed_builder::TypedBuilder;

/// The longest step a system takes: a hitch, or the first frame after loading, advances only
/// this far so a sudden jump cannot fling the model.
const MAX_STEP: f32 = 0.25;

/// Which response a system has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SystemKind {
    /// `ysm.first_order(name, input, response)`: exponential smoothing.
    First,
    /// `ysm.second_order(name, input, frequency, coefficient, response)`: a damped spring.
    Second,
}

/// One named system's state.
#[derive(Clone, Copy, Debug, Default, TypedBuilder)]
struct SystemState {
    /// The output.
    value: f32,
    /// The output's rate of change, for the second order.
    velocity: f32,
    /// Last frame's input.
    input: f32,
    /// The frame this system last advanced in; 0 before its first sample.
    stamp: u32,
}

impl SystemState {
    /// A system resting on `input`, last sampled in frame `stamp`.
    fn rest(input: f32, stamp: u32) -> Self {
        Self::builder()
            .value(input)
            .velocity(0.)
            .input(input)
            .stamp(stamp)
            .build()
    }

    /// Advances `dt` seconds toward `input` and returns the output. `params` holds the
    /// frequency, damping coefficient and response of a second-order system, or the response
    /// of a first-order one. A paused frame (`dt` of 0) holds; a non-finite result rests on
    /// the input.
    fn step(
        &mut self,
        kind: SystemKind,
        input: f32,
        params: [f32; 3],
        dt: f32,
    ) -> f32 {
        if dt <= 0. {
            return self.value;
        }
        match kind {
            SystemKind::First => {
                let [response, ..] = params;
                self.value += (input - self.value)
                    * (1. - (-response.max(0.) * dt).exp());
            },
            SystemKind::Second => {
                let [frequency, damping, response] = params;
                // Negative damping would feed energy in until the output overflows.
                let damping = damping.max(0.);
                if frequency <= 0. {
                    *self = Self::rest(input, self.stamp);
                    return input;
                }
                // The usual second-order dynamics, with the k2 bound that keeps long
                // frames stable.
                let k1 = damping / (PI * frequency);
                let k2 = (TAU * frequency).powi(-2);
                let k3 = response * damping / (TAU * frequency);
                let rate = (input - self.input) / dt;
                let stable_k2 =
                    k2.max(dt * dt / 2. + dt * k1 / 2.).max(dt * k1);
                self.value += dt * self.velocity;
                self.velocity += dt
                    * (input + k3 * rate - self.value - k1 * self.velocity)
                    / stable_k2;
            },
        }
        self.input = input;
        if !(self.value.is_finite() && self.velocity.is_finite()) {
            *self = Self::rest(input, self.stamp);
        }
        self.value
    }
}

/// An entity's systems by [`super::VariableLayout::system`] slot, and the frame they are in.
#[derive(Clone, Debug, Default)]
pub(crate) struct Systems {
    /// Each slot's state.
    states: Vec<SystemState>,
    /// The current frame, counting from 1.
    frame: u32,
    /// The current frame's length in seconds, at most [`MAX_STEP`].
    dt: f32,
}

impl Systems {
    /// `count` systems, none sampled yet; slots allocated later still grow the set.
    pub(crate) fn new(count: usize) -> Self {
        Self {
            states: vec![SystemState::default(); count],
            ..Self::default()
        }
    }

    /// Starts a frame `dt` seconds after the last.
    pub(crate) fn begin(&mut self, dt: f32) {
        self.frame = self.frame.wrapping_add(1).max(1);
        self.dt = dt.min(MAX_STEP);
    }

    /// The output of the system in `slot` this frame for `input`: the input on its first
    /// sample, otherwise advanced once per frame however often it is sampled.
    pub(crate) fn sample(
        &mut self,
        slot: u16,
        kind: SystemKind,
        input: f32,
        params: [f32; 3],
    ) -> f32 {
        let (frame, dt) = (self.frame, self.dt);
        let slot = usize::from(slot);
        if slot >= self.states.len() {
            self.states.resize(slot + 1, SystemState::default());
        }
        let Some(state) = self.states.get_mut(slot) else {
            return input;
        };
        if state.stamp == 0 {
            *state = SystemState::rest(input, frame);
            return input;
        }
        if state.stamp == frame {
            return state.value;
        }
        state.stamp = frame;
        state.step(kind, input, params, dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Samples slot 0 for `frames` frames of `dt`, the input `input` every frame, from a
    /// first frame whose input is 0.
    fn run(
        kind: SystemKind,
        params: [f32; 3],
        input: f32,
        dt: f32,
        frames: usize,
    ) -> Vec<f32> {
        let mut systems = Systems::default();
        systems.begin(dt);
        systems.sample(0, kind, 0., params);
        (0..frames)
            .map(|_| {
                systems.begin(dt);
                systems.sample(0, kind, input, params)
            })
            .collect()
    }

    /// The highest value in `values`.
    fn peak(values: &[f32]) -> f32 {
        values.iter().copied().fold(f32::MIN, f32::max)
    }

    /// A system's first sample is its input.
    #[test]
    fn first_call_returns_input() {
        let mut systems = Systems::default();
        systems.begin(0.01);
        assert_eq!(
            systems.sample(0, SystemKind::Second, 5., [1., 0.8, 0.]),
            5.
        );
    }

    /// A step settles on the new input, in both orders.
    #[test]
    fn step_converges() {
        let second = run(SystemKind::Second, [2., 1., 0.], 1., 0.01, 500);
        assert!((second.last().unwrap() - 1.).abs() < 1e-3, "{second:?}");
        let first = run(SystemKind::First, [5., 0., 0.], 1., 0.01, 500);
        assert!((first.last().unwrap() - 1.).abs() < 1e-3);
    }

    /// Light damping swings past the target; critical damping does not.
    #[test]
    fn underdamped_overshoots() {
        assert!(
            peak(&run(SystemKind::Second, [2., 0.3, 0.], 1., 0.01, 300)) > 1.05
        );
        assert!(
            peak(&run(SystemKind::Second, [2., 1., 0.], 1., 0.01, 300))
                <= 1. + 1e-4
        );
    }

    /// Frames far longer than the system's period stay bounded.
    #[test]
    fn huge_dt_stays_stable() {
        let values = run(SystemKind::Second, [3., 0.3, 0.], 1., 1., 100);
        assert!(
            values.iter().all(|v| v.is_finite() && v.abs() < 10.),
            "{values:?}"
        );
    }

    /// Sampling a system again in the same frame reads the same value without advancing it.
    #[test]
    fn once_per_frame() {
        let params = [2., 0.5, 0.];
        let mut systems = Systems::default();
        systems.begin(0.01);
        systems.sample(0, SystemKind::Second, 0., params);
        systems.sample(1, SystemKind::Second, 0., params);
        for _ in 0..20 {
            systems.begin(0.01);
            let once = systems.sample(1, SystemKind::Second, 1., params);
            let thrice = [0; 3]
                .map(|_| systems.sample(0, SystemKind::Second, 1., params));
            assert_eq!(thrice, [once; 3]);
        }
    }

    /// A paused frame leaves the value where it was.
    #[test]
    fn zero_dt_holds() {
        let params = [2., 0.5, 0.];
        let mut systems = Systems::default();
        systems.begin(0.01);
        systems.sample(0, SystemKind::Second, 0., params);
        for _ in 0..10 {
            systems.begin(0.01);
            systems.sample(0, SystemKind::Second, 1., params);
        }
        systems.begin(0.);
        let held = systems.sample(0, SystemKind::Second, 1., params);
        systems.begin(0.);
        assert_eq!(systems.sample(0, SystemKind::Second, 1., params), held);
    }

    /// Frames in which a system is not sampled do not add up into one long step.
    #[test]
    fn absence_does_not_accumulate() {
        let params = [2., 0.5, 0.];
        let continuous = run(SystemKind::Second, params, 1., 0.01, 11);
        let mut systems = Systems::default();
        systems.begin(0.01);
        systems.sample(0, SystemKind::Second, 0., params);
        for _ in 0..10 {
            systems.begin(0.01);
            systems.sample(0, SystemKind::Second, 1., params);
        }
        for _ in 0..100 {
            systems.begin(0.01);
        }
        assert_eq!(
            systems.sample(0, SystemKind::Second, 1., params),
            continuous[10]
        );
    }

    /// Negative damping is treated as none: the output swings but stays bounded.
    #[test]
    fn negative_damping_stays_bounded() {
        let values = run(SystemKind::Second, [2., -0.5, 0.], 1., 0.01, 1000);
        assert!(values.iter().all(|v| v.abs() < 3.), "{:?}", peak(&values));
    }

    /// A system without a frequency passes its input through.
    #[test]
    fn nonpositive_frequency_passes_input() {
        let values = run(SystemKind::Second, [0., 0.8, 0.], 3., 0.01, 5);
        assert_eq!(values, [3.; 5]);
    }

    /// The first order follows the same curve at any frame rate.
    #[test]
    fn first_order_is_frame_rate_independent() {
        let slow = run(SystemKind::First, [3., 0., 0.], 1., 1. / 30., 15);
        let fast = run(SystemKind::First, [3., 0., 0.], 1., 1. / 120., 60);
        let (slow, fast) = (slow.last().unwrap(), fast.last().unwrap());
        assert!((slow - fast).abs() < 1e-3, "{slow} vs {fast}");
    }
}
