//! Packet-at-a-time Ogg Opus decoding shared by clip validation and streamed playback.

use bevy::prelude::AudioSource;
use opus_pure::{OggOpusReader, OggPacket, OpusDecoder, Trim};
use rodio::{ChannelCount, SampleRate, Source};
use std::{io::Cursor, ops::Range, time::Duration};
use typed_builder::TypedBuilder;

const RATE: i32 = 48_000;
// Opus packets span at most 120 ms at 48 kHz.
const FRAMES: usize = 5760;

#[derive(TypedBuilder)]
pub(super) struct OpusStream {
    reader: OggOpusReader<Cursor<AudioSource>>,
    decoder: OpusDecoder,
    trim: Trim,
    pcm: Vec<f32>,
    #[builder(default)]
    packet: OggPacket,
    #[builder(default)]
    pending: Range<usize>,
    looping: bool,
    #[builder(default)]
    ended: bool,
}

impl OpusStream {
    /// Identifies the first Ogg packet using the page's segment count.
    pub(super) fn recognizes(source: &AudioSource) -> bool {
        let bytes = source.as_ref();
        bytes.starts_with(b"OggS")
            && bytes.get(26).is_some_and(|count| {
                bytes
                    .get(27 + usize::from(*count)..)
                    .is_some_and(|packet| packet.starts_with(b"OpusHead"))
            })
    }

    /// Sets up the stream's channel layout, header gain, encoder delay and final-page trimming.
    pub(super) fn new(
        source: AudioSource,
        looping: bool,
    ) -> opus_pure::Result<Self> {
        let reader = OggOpusReader::new(Cursor::new(source))?;
        let channels = usize::from(reader.head().channel_count);
        Ok(Self::builder()
            .decoder(reader.head().decoder(RATE)?)
            .trim(Trim::new(reader.head(), RATE, channels)?)
            .pcm(vec![0.; FRAMES * channels])
            .reader(reader)
            .looping(looping)
            .build())
    }

    /// Decodes into reusable storage and selects just the audible interleaved samples.
    pub(super) fn packet(&mut self) -> opus_pure::Result<Option<&[f32]>> {
        loop {
            if !self.reader.read_packet_into(&mut self.packet)? {
                if !self.looping || self.trim.samples_emitted() == 0 {
                    return Ok(None);
                }
                self.reader.rewind()?;
                self.decoder.reset_state()?;
                self.trim = Trim::new(
                    self.reader.head(),
                    RATE,
                    usize::from(self.reader.head().channel_count),
                )?;
                continue;
            }
            let frames = self.decoder.decode(
                &self.packet.data,
                FRAMES,
                &mut self.pcm,
            )?;
            self.pending = self.trim.keep_range(
                &self.packet,
                frames * usize::from(self.reader.head().channel_count),
            );
            if !self.pending.is_empty() {
                return Ok(self.pcm.get(self.pending.clone()));
            }
        }
    }
}

impl Iterator for OpusStream {
    type Item = f32;
    /// Delivers the current packet before decoding another; corruption ends just this voice.
    fn next(&mut self) -> Option<f32> {
        if self.pending.is_empty() {
            if self.ended {
                return None;
            }
            match self.packet() {
                Ok(Some(_)) => {},
                result => {
                    if let Err(error) = result {
                        tracing::warn!("cannot decode Opus packet: {error}");
                    }
                    self.ended = true;
                    return None;
                },
            }
        }
        self.pcm.get(self.pending.next()?).copied()
    }
}

impl Source for OpusStream {
    /// The decoded format is stable across packets and wraps.
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    /// Mono and stereo use Opus mapping family zero.
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(u16::from(self.reader.head().channel_count))
            .expect("validated Opus channels")
    }
    /// Ogg Opus granules use the 48 kHz clock.
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(48_000).expect("nonzero rate")
    }
    /// Duration is discovered as the stream is read.
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::PreparedSound;
    use bevy::prelude::Assets;
    use std::sync::Arc;

    /// Both playback paths remove the encoder delay and tail padding, including at loop boundaries.
    #[test]
    fn cached_and_streamed_opus_match_across_wraps() {
        let bytes = &include_bytes!("../../tests/fixtures/audio/tone.ogg")[..];
        let mut assets = Assets::default();
        let clip = PreparedSound::from_bytes(Arc::from(bytes))
            .unwrap()
            .register(&mut assets);
        let source = assets.get(clip.handle()).unwrap();
        let pcm: Vec<_> =
            clip.cached_samples(source).unwrap().clone().collect();
        assert_eq!(pcm.len(), 2400);
        assert!(
            pcm.iter().all(|v| v.is_finite())
                && pcm.iter().any(|v| v.abs() > 0.01)
        );
        let once: Vec<_> =
            PreparedSound::stream(source, false).unwrap().collect();
        assert_eq!(once, pcm);
        let repeated: Vec<_> = PreparedSound::stream(source, true)
            .unwrap()
            .take(2 * pcm.len())
            .collect();
        assert_eq!(repeated.len(), 2 * pcm.len());
        for period in repeated.chunks(pcm.len()) {
            assert_eq!(period, pcm);
        }
    }
}
