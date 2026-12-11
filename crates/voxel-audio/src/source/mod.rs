//! Playback policy shared by listener-relative voices and the dry input of the headphone renderer.

mod stream;

use std::{error::Error, io::Cursor, time::Duration};

use bevy::prelude::*;
use rodio::{ChannelCount, Decoder, SampleRate, Source, buffer::SamplesBuffer};
use voxel_assets::SoundClip;

use stream::StreamedPcm;

/// An instance retains either a cheap PCM cursor or the encoded bytes needed by a streaming worker.
#[derive(Asset, TypePath, Clone)]
pub(crate) struct DrySound {
    clip: ClipData,
    looping: bool,
}

#[derive(Clone)]
enum ClipData {
    Cached(SamplesBuffer),
    Stream(AudioSource),
}

impl DrySound {
    /// Selects storage from the loaded clip independently of its bus and position.
    pub(crate) fn new(
        clip: &SoundClip,
        source: &AudioSource,
        looping: bool,
    ) -> Self {
        let clip = match clip.cached_samples(source) {
            Some(samples) => ClipData::Cached(samples.clone()),
            None => ClipData::Stream(source.clone()),
        };
        Self { clip, looping }
    }
}

impl Decodable for DrySound {
    type Decoder = DryCursor;

    /// Opens an independent cursor before pitch, device resampling or spatial rendering.
    fn decoder(&self) -> Self::Decoder {
        match &self.clip {
            ClipData::Cached(pcm) => DryCursor {
                channels: pcm.channels(),
                rate: pcm.sample_rate(),
                samples: if self.looping {
                    // Cycle rewinds a shallow PCM cursor without reopening Vorbis or changing format.
                    Box::new(pcm.clone().cycle())
                } else {
                    Box::new(pcm.clone())
                },
            },
            ClipData::Stream(encoded) => {
                DryCursor::stream(encoded, self.looping).unwrap_or_else(
                    |error| {
                        tracing::warn!("cannot start streaming audio: {error}");
                        DryCursor {
                            channels: ChannelCount::MIN,
                            rate: rodio::source::Empty::new().sample_rate(),
                            samples: Box::new(std::iter::empty()),
                        }
                    },
                )
            },
        }
    }
}

/// Presents one continuous format so resamplers keep their phase and buffers across loop boundaries.
pub(crate) struct DryCursor {
    samples: Box<dyn Iterator<Item = f32> + Send>,
    channels: ChannelCount,
    rate: SampleRate,
}

impl DryCursor {
    /// Opens the first Vorbis span on voice setup and transfers further decoding and rewinds to the worker.
    fn stream(
        encoded: &AudioSource,
        looping: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let bytes = Cursor::new(encoded.clone());
        let decoder: Box<dyn Source + Send> = if looping {
            Box::new(Decoder::new_looped(bytes)?)
        } else {
            Box::new(Decoder::new(bytes)?)
        };
        Ok(Self {
            channels: decoder.channels(),
            rate: decoder.sample_rate(),
            samples: Box::new(StreamedPcm::new(decoder)?),
        })
    }
}

impl Iterator for DryCursor {
    type Item = f32;

    /// Advances only this voice's cursor over the prepared samples.
    fn next(&mut self) -> Option<f32> {
        self.samples.next()
    }
}

impl Source for DryCursor {
    /// Neither packet boundaries nor loop boundaries change the output format.
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    /// Preserves the original channel count for flat playback or headphone downmixing.
    fn channels(&self) -> ChannelCount {
        self.channels
    }
    /// Pitch and resampling are applied downstream of the source.
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    /// A compressed clip can have unknown duration or loop indefinitely.
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Two independent cursors wrap over the same loaded effect and replaced bytes bypass the stale cache.
    #[test]
    fn cached_loops_match_the_encoded_samples_at_every_wrap() {
        let mut assets = Assets::default();
        let chime = include_bytes!(
            "../../../../assets/content/assets/horizon/sounds/ui/chime.ogg"
        );
        let clip =
            SoundClip::from_bytes(Arc::from(&chime[..]), &mut assets).unwrap();
        let encoded = assets.get(clip.handle()).unwrap();
        let expected: Vec<_> = encoded.decoder().collect();
        let looping = DrySound::new(&clip, encoded, true);
        assert!(matches!(looping.clip, ClipData::Cached(_)));
        let mut first = looping.decoder();
        for sample in expected.iter().cycle().take(3 * expected.len() + 7) {
            assert_eq!(first.next().map(f32::to_bits), Some(sample.to_bits()));
        }
        assert!(
            looping
                .decoder()
                .take(expected.len())
                .eq(expected.iter().copied())
        );
        let wind = include_bytes!(
            "../../../../assets/content/assets/horizon/sounds/ambient/wind.ogg"
        );
        let long =
            SoundClip::from_bytes(Arc::from(&wind[..]), &mut assets).unwrap();
        let encoded = assets.get(long.handle()).unwrap();
        for sound in [&clip, &long] {
            assert!(matches!(
                DrySound::new(sound, encoded, true).clip,
                ClipData::Stream(_)
            ));
        }
    }
}
