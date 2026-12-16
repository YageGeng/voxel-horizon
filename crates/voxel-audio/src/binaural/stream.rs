//! Block convolution behind Rodio's interleaved stereo sample iterator.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use bevy::audio::Decodable;
use rodio::{
    Source,
    source::{Speed, UniformSourceIterator},
};
use sofar::render::RealtimeRenderer;
use typed_builder::TypedBuilder;

use super::{Acoustics, BLOCK, SAMPLE_RATE, SpatialEmitter};
use crate::source::DryCursor;

pub(super) const RATE: NonZeroU32 =
    NonZeroU32::new(SAMPLE_RATE).expect("nonzero measurement rate");
const STEREO: NonZeroU16 = NonZeroU16::new(2).expect("stereo");

/// Buffers one stereo partition and keeps the FIR history alive through the end of a one-shot.
#[derive(TypedBuilder)]
// Decodable exposes the stream to sinks, but construction requires the live mixer controls.
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct BinauralStream {
    input: UniformSourceIterator<Speed<DryCursor>>,
    renderer: RealtimeRenderer,
    tail: usize,
    gain: f32,
    controls: Arc<Acoustics>,
    pole: f32,
    #[builder(default)]
    filtered: f32,
    #[builder(default = [0.; BLOCK])]
    left: [f32; BLOCK],
    #[builder(default = [0.; BLOCK])]
    right: [f32; BLOCK],
    #[builder(default)]
    cursor: usize,
    #[builder(default)]
    valid: usize,
}

impl BinauralStream {
    /// Converts dry audio to the measurement rate; the convolution itself always runs at real time.
    pub(super) fn new(
        emitter: &SpatialEmitter,
        renderer: RealtimeRenderer,
        tail: usize,
        controls: Arc<Acoustics>,
    ) -> Self {
        let pitched = emitter.dry.decoder().speed(emitter.pitch);
        let channels = pitched.channels();
        Self::builder()
            .input(UniformSourceIterator::new(pitched, channels, RATE))
            .renderer(renderer)
            .tail(tail)
            .gain(f32::from_bits(controls.gain.load(Ordering::Relaxed)))
            .pole(f32::from_bits(controls.pole.load(Ordering::Relaxed)))
            .controls(controls)
            .build()
    }

    /// Downmixes a point source and pads its final block with exactly enough silence to drain the filter.
    fn refill(&mut self) -> bool {
        let mut mono = [0.; BLOCK];
        let channels = self.input.channels().get();
        let channel_gain = f32::from(channels).recip();
        let mut frames = 0;
        // Ramp both controls across the block; never lock or compute filter
        // coefficients in the callback when the listener crosses the surface.
        let target = f32::from_bits(self.controls.gain.load(Ordering::Relaxed));
        let pole = f32::from_bits(self.controls.pole.load(Ordering::Relaxed));
        let step = (target - self.gain) / BLOCK as f32;
        let pole_step = (pole - self.pole) / BLOCK as f32;
        for frame in &mut mono {
            let Some(first) = self.input.next() else {
                break;
            };
            let sum = first
                + (&mut self.input)
                    .take(usize::from(channels - 1))
                    .sum::<f32>();
            self.gain += step;
            self.pole += pole_step;
            // A zero pole passes the original dry sum through unchanged.
            self.filtered = sum + self.pole * (self.filtered - sum);
            *frame = self.filtered * self.gain * channel_gain;
            frames += 1;
        }
        self.gain = target;
        self.pole = pole;
        let padding = self.tail.min(BLOCK - frames);
        self.tail -= padding;
        self.valid = (frames + padding) * 2;
        self.cursor = 0;
        if self.valid == 0 {
            return false;
        }
        self.renderer
            .process_block(&mono, &mut self.left, &mut self.right)
            .expect("buffers match the fixed convolution partition");
        true
    }
}

impl Iterator for BinauralStream {
    type Item = f32;

    /// Delivers the next left or right sample from the rendered block.
    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor == self.valid && !self.refill() {
            return None;
        }
        let ear = if self.cursor.is_multiple_of(2) {
            &self.left
        } else {
            &self.right
        };
        let sample = ear.get(self.cursor / 2).copied();
        self.cursor += 1;
        sample
    }
}

impl Source for BinauralStream {
    /// The output format stays constant across all Vorbis spans.
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    /// Each output frame contains one sample per ear.
    fn channels(&self) -> NonZeroU16 {
        STEREO
    }
    /// The device mixer resamples the stereo result to the output rate.
    fn sample_rate(&self) -> NonZeroU32 {
        RATE
    }
    /// Encoded input can have unknown duration or loop indefinitely.
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}
