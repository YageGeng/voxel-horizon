//! One controller of the chain: what it plays, how far in, and how it blends in and out.

use std::sync::Arc;

use glam::Vec3;
use typed_builder::TypedBuilder;

use crate::animation::{Animation, LoopMode};
use crate::frame::YsmFrame;
use crate::molang::Env;
use crate::pose::{BonePose, Pose};

/// Seconds a stopped layer takes to give its bones back.
pub(super) const FADE: f32 = 0.15;

/// How a new animation blends in from the pose before it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Transition {
    /// At once.
    #[default]
    Instant,
    /// Linearly over this many seconds.
    Linear(f32),
    /// Along a curve of (seconds, weight of the old pose) points, sorted by time, from 1
    /// down to 0; it ends at the last point.
    Curve(Arc<[(f32, f32)]>),
}

impl From<f32> for Transition {
    /// A linear transition over `seconds`; at once when not above 0.
    fn from(seconds: f32) -> Self {
        if seconds > 0. {
            Self::Linear(seconds)
        } else {
            Self::Instant
        }
    }
}

impl Transition {
    /// How far in the new animation is after `elapsed` seconds, from 0 to 1; `None` once
    /// the transition is over (at once for [`Self::Instant`]).
    pub(super) fn progress(&self, elapsed: f32) -> Option<f32> {
        match self {
            Self::Instant => None,
            Self::Linear(seconds) => {
                (elapsed < *seconds).then(|| (elapsed / seconds).max(0.))
            },
            Self::Curve(points) => {
                let (&(end, _), rest) = points.split_last()?;
                if elapsed >= end || rest.is_empty() {
                    return None;
                }
                // The old pose's weight, linear between the points around `elapsed`.
                let old = points
                    .windows(2)
                    .find_map(|pair| match pair {
                        [(t0, w0), (t1, w1)] if elapsed < *t1 => {
                            let span = t1 - t0;
                            let along = if span > 0. {
                                ((elapsed - t0) / span).clamp(0., 1.)
                            } else {
                                1.
                            };
                            Some(w0 + (w1 - w0) * along)
                        },
                        _ => None,
                    })
                    .unwrap_or(0.);
                Some((1. - old).clamp(0., 1.))
            },
        }
    }
}

/// What the chain asks of a layer this frame.
pub(super) enum Want<'a> {
    /// Play `animation` called `name`; `restart` starts it over even if it is playing.
    Play {
        /// The animation's name.
        name: &'a str,
        /// The animation.
        animation: &'a Arc<Animation>,
        /// Start over even when already playing it.
        restart: bool,
        /// How it blends in, in place of the layer's own.
        transition: Option<&'a Transition>,
        /// How it plays past its end, in place of its own.
        mode: Option<LoopMode>,
    },
    /// Carry on with whatever plays until it finishes.
    Keep,
    /// Stop and fade out.
    Stop,
}

impl<'a> Want<'a> {
    /// Plays the animation `found`, if any; otherwise stops.
    pub(super) fn found(
        found: Option<(&'a str, &'a Arc<Animation>)>,
        restart: bool,
    ) -> Self {
        found.map_or(Self::Stop, |(name, animation)| Self::Play {
            name,
            animation,
            restart,
            transition: None,
            mode: None,
        })
    }

    /// The same request, a new animation blending in by `transition` when given.
    pub(super) fn blending(mut self, by: Option<&'a Transition>) -> Self {
        if let Self::Play { transition, .. } = &mut self {
            *transition = by;
        }
        self
    }
}

/// Which channels of each bone the animations of one Bedrock state have written this
/// frame: where another of them writes again it adds (rotation, position) or multiplies
/// (scale) instead of replacing.
#[derive(Debug, Default)]
pub(super) struct Mix(Vec<u8>);

impl Mix {
    /// Rotation was written.
    const ROTATION: u8 = 1;
    /// Position was written.
    const POSITION: u8 = 2;
    /// Scale was written.
    const SCALE: u8 = 4;

    /// Starts a frame over `bones` bones with nothing written.
    pub(super) fn reset(&mut self, bones: usize) {
        self.0.clear();
        self.0.resize(bones, 0);
    }

    /// Marks `channel` of `bone` written; whether it already was.
    fn mark(&mut self, bone: u16, channel: u8) -> bool {
        self.0.get_mut(usize::from(bone)).is_some_and(|flags| {
            let before = *flags & channel != 0;
            *flags |= channel;
            before
        })
    }
}

/// What a layer reads besides its request.
pub(super) struct Frame<'f, 'e> {
    /// Molang environment of the entity.
    pub env: &'f mut Env<'e>,
    /// Seconds since the last frame.
    pub dt: f32,
    /// Last frame's pose before the head turned, which blends start from.
    pub committed: &'f Pose,
}

/// Which channels a layer wrote to a bone.
#[derive(Clone, Copy, Debug, TypedBuilder)]
pub(super) struct Written {
    /// The bone.
    bone: u16,
    /// What was written.
    value: BonePose,
    /// Whether rotation was written.
    rotation: bool,
    /// Whether position was written.
    position: bool,
}

/// An animation in progress.
#[derive(TypedBuilder)]
pub(super) struct Playing {
    /// Dropping this owner ends all sounds started in this iteration.
    #[builder(default)]
    sound_owner: Option<Arc<()>>,
    /// Its name, to tell whether a request asks for it again.
    name: String,
    /// The animation.
    animation: Arc<Animation>,
    /// The loop mode in effect: the file's, or forced to loop by the main controller.
    mode: LoopMode,
    /// Seconds into the current round, after the blend-in.
    #[builder(default)]
    time: f32,
    /// Seconds into the blend-in and the pose it started from; `None` once blended in.
    #[builder(default)]
    blend: Option<(f32, Pose)>,
    /// How it blends in.
    #[builder(default)]
    transition: Transition,
    /// Whether a looping animation has come round at least once.
    #[builder(default)]
    wrapped: bool,
    /// The next timeline entry to run.
    #[builder(default)]
    cursor: usize,
    /// Whether it gives no bones this frame (YSM's pause: time still runs).
    #[builder(default)]
    paused: bool,
}

impl Playing {
    /// Advances the blend-in or the clock by `dt` and runs the timeline entries the clock
    /// passed. A loop that comes round first finishes the last round's entries, and its
    /// clock restarts, so it never grows past one round.
    fn advance(&mut self, dt: f32, env: &mut Env<'_>) {
        match &mut self.blend {
            Some((elapsed, _)) => {
                *elapsed += dt;
                if self.transition.progress(*elapsed).is_none() {
                    self.blend = None;
                }
            },
            None => self.time += dt,
        }
        // A muted layer keeps running timeline scripts, including their variable writes.
        // Detach only the audio output while consuming the keys crossed this frame.
        let muted_output = env.sounds.take_if(|_| self.paused);
        env.sound_context(&mut self.sound_owner);
        let animation = &self.animation;
        let length = animation.length;
        if self.mode.wraps(length) && self.time >= length {
            env.anim_time = length;
            for (_, program) in animation.timeline.iter().skip(self.cursor) {
                program.eval(env);
            }
            self.sound_owner = None;
            env.sound_context(&mut self.sound_owner);
            self.cursor = 0;
            self.time %= length;
            self.wrapped = true;
        }
        let local = self.local_time();
        env.anim_time = local;
        while let Some((time, program)) = animation.timeline.get(self.cursor) {
            if *time > local {
                break;
            }
            program.eval(env);
            self.cursor += 1;
        }
        if let Some(output) = muted_output {
            env.sounds = Some(output);
        }
    }

    /// The time to sample.
    fn local_time(&self) -> f32 {
        self.mode.local_time(self.animation.length, self.time)
    }

    /// Whether a play-once animation has ended.
    fn finished(&self) -> bool {
        self.mode.finished(self.animation.length, self.time)
    }

    /// Whether it has played through: a loop's first round, a held animation's last
    /// frame, or a play-once animation's end.
    fn done(&self) -> bool {
        match self.mode {
            LoopMode::Loop => self.wrapped,
            LoopMode::Hold => self.time >= self.animation.length,
            LoopMode::Once => self.finished(),
        }
    }
}

/// A stopped animation's last output, fading toward the layers below.
pub(super) struct Fading {
    /// What it last wrote.
    written: Vec<Written>,
    /// Seconds left.
    remaining: f32,
}

impl Fading {
    /// Counts `dt` off the fade; false once it is over.
    fn advance(&mut self, dt: f32) -> bool {
        self.remaining -= dt;
        self.remaining > 0.
    }

    /// Blends what it last wrote over `work`, weighted by the time left.
    fn apply(&self, work: &mut Pose) {
        let weight = (self.remaining / FADE).clamp(0., 1.);
        for w in &self.written {
            let Some(bone) = work.0.get_mut(usize::from(w.bone)) else {
                continue;
            };
            if w.rotation {
                bone.rotation =
                    bone.rotation.euler_nlerp(w.value.rotation, weight);
            }
            if w.position {
                bone.position = bone.position.lerp(w.value.position, weight);
            }
        }
    }
}

/// One controller.
#[derive(TypedBuilder)]
pub(super) struct Layer {
    /// How a new animation blends in.
    transition: Transition,
    /// Whether rotation adds to the layers below instead of replacing them (parallel).
    additive: bool,
    /// Whether every animation loops whatever its file says (main and use).
    force_loop: bool,
    /// What plays.
    #[builder(default)]
    playing: Option<Playing>,
    /// What stopped.
    #[builder(default)]
    fading: Option<Fading>,
    /// A play-once animation that ended and is not replayed while still asked for.
    #[builder(default)]
    finished: Option<String>,
    /// This frame's output, kept for a fade.
    #[builder(default)]
    written: Vec<Written>,
}

impl Layer {
    /// A layer that blends new animations in by `transition`.
    pub(super) fn new(
        transition: Transition,
        additive: bool,
        force_loop: bool,
    ) -> Self {
        Self::builder()
            .transition(transition)
            .additive(additive)
            .force_loop(force_loop)
            .build()
    }

    /// Ends local audio when an arm animation is suspended while preserving its pose and clock.
    pub(super) fn release_sounds(&mut self) {
        if let Some(playing) = &mut self.playing {
            playing.sound_owner = None;
        }
    }

    /// Binds a controller script to its playing iteration, or its own idle lifetime before it starts one.
    pub(super) fn bind_sound_context(
        &mut self,
        idle: &mut Option<Arc<()>>,
        env: &mut Env<'_>,
    ) {
        let owner = self
            .playing
            .as_mut()
            .map_or(idle, |playing| &mut playing.sound_owner);
        env.sound_context(owner);
    }

    /// The name of what plays.
    pub(super) fn current(&self) -> Option<&str> {
        self.playing.as_ref().map(|p| p.name.as_str())
    }

    /// Applies a selection at its call site and reports whether the active animation changed.
    pub(super) fn select(&mut self, want: Want<'_>, committed: &Pose) -> bool {
        match want {
            Want::Play {
                name,
                animation,
                restart,
                transition,
                mode,
            } => {
                let same = self.current() == Some(name);
                let ended = self.finished.as_deref() == Some(name);
                if !restart && (same || ended) {
                    return false;
                }
                self.start(name, animation, committed, transition);
                if let (Some(playing), Some(mode)) = (&mut self.playing, mode) {
                    playing.mode = mode;
                }
                true
            },
            Want::Keep => false,
            Want::Stop => {
                self.finished = None;
                let changed = self.playing.is_some();
                self.stop();
                changed
            },
        }
    }

    /// Runs one frame: takes `want`, advances time and timeline, and writes its bones over
    /// `work`. A `paused` layer keeps time but writes nothing.
    pub(super) fn tick(
        &mut self,
        want: Want<'_>,
        paused: bool,
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
        mix: Option<&mut Mix>,
    ) {
        self.select(want, frame.committed);
        if let Some(playing) = &mut self.playing {
            playing.paused = paused;
            playing.advance(frame.dt, frame.env);
            if playing.finished() {
                self.finished = Some(playing.name.clone());
                self.stop();
            }
        }
        // The frame that stops a layer counts toward its fade.
        if self.fading.as_mut().is_some_and(|f| !f.advance(frame.dt)) {
            self.fading = None;
        }
        if let Some(fading) = &self.fading {
            fading.apply(work);
        }
        self.sample(frame, work, mix);
    }

    /// Whether what plays has played through (see [`Playing::done`]); true when
    /// nothing plays.
    pub(super) fn done(&self) -> bool {
        self.playing.as_ref().is_none_or(Playing::done)
    }

    /// Starts `animation`, the current one fading out; it blends in by `transition`, else
    /// by the layer's own.
    pub(super) fn start(
        &mut self,
        name: &str,
        animation: &Arc<Animation>,
        committed: &Pose,
        transition: Option<&Transition>,
    ) {
        self.stop();
        self.finished = None;
        let mode = if self.force_loop {
            LoopMode::Loop
        } else {
            animation.mode
        };
        let transition = transition.unwrap_or(&self.transition).clone();
        let blend = transition
            .progress(0.)
            .is_some()
            .then(|| (0., committed.clone()));
        self.playing = Some(
            Playing::builder()
                .name(name.to_owned())
                .animation(Arc::clone(animation))
                .mode(mode)
                .blend(blend)
                .transition(transition)
                .build(),
        );
    }

    /// Places a newly started clip at its network age and skips past timeline events.
    pub(super) fn seek(&mut self, elapsed: f32) {
        let Some(play) = &mut self.playing else {
            return;
        };
        if elapsed <= 0. {
            return;
        }
        if let Some((age, _)) = &mut play.blend
            && play.transition.progress(elapsed).is_some()
        {
            *age = elapsed;
            return;
        }
        let blend = match &play.transition {
            Transition::Instant => 0.,
            Transition::Linear(length) => *length,
            Transition::Curve(points) => {
                points.last().map_or(0., |point| point.0)
            },
        };
        play.blend = None;
        play.time = (elapsed - blend).max(0.);
        if play.mode.wraps(play.animation.length)
            && play.time >= play.animation.length
        {
            play.time %= play.animation.length;
            play.wrapped = true;
        }
        play.cursor = play
            .animation
            .timeline
            .partition_point(|(at, _)| *at < play.time);
    }

    /// Drops what plays and what fades at once.
    pub(super) fn reset(&mut self) {
        self.playing = None;
        self.fading = None;
        self.finished = None;
        self.written.clear();
    }

    /// Stops what plays, fading its last output out.
    pub(super) fn stop(&mut self) {
        if self.playing.take().is_some() && !self.written.is_empty() {
            self.fading = Some(Fading {
                written: std::mem::take(&mut self.written),
                remaining: FADE,
            });
        }
        self.written.clear();
    }

    /// Writes what plays over `work` and remembers it for a fade.
    fn sample(
        &mut self,
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
        mut mix: Option<&mut Mix>,
    ) {
        let Some(playing) = &self.playing else {
            return;
        };
        if playing.paused {
            return;
        }
        let local = playing.local_time();
        let alpha = playing.blend.as_ref().map(|(elapsed, from)| {
            (playing.transition.progress(*elapsed).unwrap_or(1.), from)
        });
        frame.env.anim_time = local;
        let weight = playing
            .animation
            .blend_weight
            .as_ref()
            .map(|weight| weight.value(frame.env));
        self.written.clear();
        for track in &playing.animation.tracks {
            let Some(bone) = work.0.get_mut(usize::from(track.bone)) else {
                continue;
            };
            let from = alpha.map(|(a, from)| (a, from.bone(track.bone)));
            let mut written = Written::builder()
                .bone(track.bone)
                .value(*bone)
                .rotation(false)
                .position(false)
                .build();
            if let Some(channel) = &track.rotation {
                let mut value = channel.sample(local, frame.env);
                if let Some(weight) = weight {
                    value *= weight;
                }
                let again = mix
                    .as_deref_mut()
                    .is_some_and(|mix| mix.mark(track.bone, Mix::ROTATION));
                // A second animation of a state blends in from nothing: the pose it
                // left already came in with the first.
                if let Some((a, from)) = from {
                    value = if again {
                        value * a
                    } else {
                        from.rotation.euler_nlerp(value, a)
                    };
                }
                bone.rotation = if self.additive || again {
                    bone.rotation + value
                } else {
                    value
                };
                written.rotation = true;
            }
            if let Some(channel) = &track.position {
                let mut value = channel.sample(local, frame.env);
                if let Some(weight) = weight {
                    value *= weight;
                }
                let again = mix
                    .as_deref_mut()
                    .is_some_and(|mix| mix.mark(track.bone, Mix::POSITION));
                if let Some((a, from)) = from {
                    value = if again {
                        value * a
                    } else {
                        from.position.lerp(value, a)
                    };
                }
                bone.position =
                    if again { bone.position + value } else { value };
                written.position = true;
            }
            // Scale snaps in and out.
            if let Some(channel) = &track.scale {
                let mut value = channel.sample(local, frame.env);
                if let Some(weight) = weight {
                    value = Vec3::ONE + (value - Vec3::ONE) * weight;
                }
                let again = mix
                    .as_deref_mut()
                    .is_some_and(|mix| mix.mark(track.bone, Mix::SCALE));
                bone.scale = if again { bone.scale * value } else { value };
            }
            written.value = *bone;
            self.written.push(written);
        }
    }
}
