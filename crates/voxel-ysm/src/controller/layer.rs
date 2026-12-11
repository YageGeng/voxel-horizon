//! One controller of the chain: what it plays, how far in, and how it blends in and out.

use std::sync::Arc;

use typed_builder::TypedBuilder;

use crate::animation::{Animation, LoopMode};
use crate::frame::YsmFrame;
use crate::molang::Env;
use crate::pose::{BonePose, Pose};

/// Seconds a stopped layer takes to give its bones back.
pub(super) const FADE: f32 = 0.15;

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
    fn advance(&mut self, dt: f32, blend_in: f32, env: &mut Env<'_>) {
        match &mut self.blend {
            Some((elapsed, _)) => {
                *elapsed += dt;
                if *elapsed >= blend_in {
                    self.blend = None;
                }
            },
            None => self.time += dt,
        }
        let animation = &self.animation;
        let length = animation.length;
        if self.mode.wraps(length) && self.time >= length {
            env.anim_time = length;
            for (_, program) in
                animation.timeline.get(self.cursor..).into_iter().flatten()
            {
                program.eval(env);
            }
            self.cursor = 0;
            self.time %= length;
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
    }

    /// The time to sample.
    fn local_time(&self) -> f32 {
        self.mode.local_time(self.animation.length, self.time)
    }

    /// Whether a play-once animation has ended.
    fn finished(&self) -> bool {
        self.mode.finished(self.animation.length, self.time)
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
    /// Seconds a new animation takes to blend in.
    blend_in: f32,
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
    /// A layer that blends in over `blend_in` seconds.
    pub(super) fn new(blend_in: f32, additive: bool, force_loop: bool) -> Self {
        Self::builder()
            .blend_in(blend_in)
            .additive(additive)
            .force_loop(force_loop)
            .build()
    }

    /// The name of what plays.
    pub(super) fn current(&self) -> Option<&str> {
        self.playing.as_ref().map(|p| p.name.as_str())
    }

    /// Runs one frame: takes `want`, advances time and timeline, and writes its bones over
    /// `work`. A `paused` layer keeps time but writes nothing.
    pub(super) fn tick(
        &mut self,
        want: Want<'_>,
        paused: bool,
        frame: &mut Frame<'_, '_>,
        work: &mut Pose,
    ) {
        match want {
            Want::Play {
                name,
                animation,
                restart,
            } => {
                let same = self.current() == Some(name);
                let ended = self.finished.as_deref() == Some(name);
                if restart || !(same || ended) {
                    self.start(name, animation, frame.committed);
                }
            },
            Want::Keep => {},
            Want::Stop => {
                self.finished = None;
                self.stop();
            },
        }
        if let Some(playing) = &mut self.playing {
            playing.paused = paused;
            playing.advance(frame.dt, self.blend_in, frame.env);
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
        self.sample(frame, work);
    }

    /// Starts `animation`, the current one fading out.
    pub(super) fn start(
        &mut self,
        name: &str,
        animation: &Arc<Animation>,
        committed: &Pose,
    ) {
        self.stop();
        self.finished = None;
        let mode = if self.force_loop {
            LoopMode::Loop
        } else {
            animation.mode
        };
        let blend = (self.blend_in > 0.).then(|| (0., committed.clone()));
        self.playing = Some(
            Playing::builder()
                .name(name.to_owned())
                .animation(Arc::clone(animation))
                .mode(mode)
                .blend(blend)
                .build(),
        );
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
    fn sample(&mut self, frame: &mut Frame<'_, '_>, work: &mut Pose) {
        let Some(playing) = &self.playing else {
            return;
        };
        if playing.paused {
            return;
        }
        let local = playing.local_time();
        let alpha = playing.blend.as_ref().map(|(elapsed, from)| {
            ((elapsed / self.blend_in).clamp(0., 1.), from)
        });
        frame.env.anim_time = local;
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
                if let Some((a, from)) = from {
                    value = from.rotation.euler_nlerp(value, a);
                }
                bone.rotation = if self.additive {
                    bone.rotation + value
                } else {
                    value
                };
                written.rotation = true;
            }
            if let Some(channel) = &track.position {
                let mut value = channel.sample(local, frame.env);
                if let Some((a, from)) = from {
                    value = from.position.lerp(value, a);
                }
                bone.position = value;
                written.position = true;
            }
            // Scale snaps in and out.
            if let Some(channel) = &track.scale {
                bone.scale = channel.sample(local, frame.env);
            }
            written.value = *bone;
            self.written.push(written);
        }
    }
}
