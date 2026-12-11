//! Bounded read-ahead for long clips. Only the producer waits when playback pauses or slows down.

use std::io;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::thread;

use rodio::{ChannelCount, Source, source::UniformSourceIterator};
use typed_builder::TypedBuilder;

const BLOCK_SAMPLES: usize = 1024;
const QUEUED_BLOCKS: usize = 8;

/// Fixed-size messages avoid allocating and freeing packet buffers in the device callback.
struct PcmBlock {
    samples: [f32; BLOCK_SAMPLES],
    len: usize,
}

impl PcmBlock {
    /// Reads whole interleaved frames so even a temporary underrun preserves channel alignment.
    fn read(input: &mut impl Source) -> Self {
        let mut block = Self {
            samples: [0.; BLOCK_SAMPLES],
            len: 0,
        };
        let channels = usize::from(input.channels().get());
        let capacity = BLOCK_SAMPLES - BLOCK_SAMPLES % channels;
        for (slot, sample) in block.samples.iter_mut().zip(input.take(capacity))
        {
            *slot = sample;
            block.len += 1;
        }
        block
    }
}

/// Each voice has one bounded queue, including while its compressed stream rewinds in the worker.
#[derive(TypedBuilder)]
pub(super) struct StreamedPcm {
    queue: Receiver<PcmBlock>,
    current: PcmBlock,
    #[builder(default)]
    cursor: usize,
    channels: ChannelCount,
}

impl StreamedPcm {
    /// Primes the first block at voice setup and transfers the decoder to a cancellable producer.
    pub(super) fn new(input: impl Source + Send + 'static) -> io::Result<Self> {
        let channels = input.channels();
        let rate = input.sample_rate();
        // Normalize changing Vorbis spans on the producer side before publishing PCM.
        let mut input = UniformSourceIterator::new(input, channels, rate);
        let first = PcmBlock::read(&mut input);
        let (sender, queue) = sync_channel(QUEUED_BLOCKS);
        thread::Builder::new()
            .name("voxel-audio-decode".into())
            .spawn(move || {
                loop {
                    let block = PcmBlock::read(&mut input);
                    // Dropping the voice disconnects and wakes even a producer blocked on a full queue.
                    if block.len == 0 || sender.send(block).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self::builder()
            .queue(queue)
            .current(first)
            .channels(channels)
            .build())
    }
}

impl Iterator for StreamedPcm {
    type Item = f32;

    /// The callback takes ready blocks without waiting; an underrun inserts whole silent frames.
    fn next(&mut self) -> Option<f32> {
        if self.cursor == self.current.len {
            match self.queue.try_recv() {
                Ok(block) => self.current = block,
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {
                    // Retry after a small batch of whole frames, even on multichannel streams.
                    let channels = usize::from(self.channels.get());
                    let silence = channels * (128 / channels).max(1);
                    self.current
                        .samples
                        .iter_mut()
                        .take(silence)
                        .for_each(|s| *s = 0.);
                    self.current.len = silence;
                },
            };
            self.cursor = 0;
        }
        let sample = self.current.samples.get(self.cursor).copied();
        self.cursor += 1;
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::{SampleRate, buffer::SamplesBuffer, source};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;
    const TIMEOUT: Duration = Duration::from_secs(5);

    /// A paused consumer bounds decoding and dropping it releases a worker waiting on a full queue.
    #[test]
    fn dropping_a_full_queue_stops_the_producer() {
        let (progress, produced) = channel();
        let block = SamplesBuffer::new(
            ChannelCount::MIN,
            SampleRate::new(48_000).unwrap(),
            vec![1.; BLOCK_SAMPLES],
        );
        let input = source::from_factory(move || {
            progress.send(()).unwrap();
            Some(block.clone())
        });
        let stream = StreamedPcm::new(input).unwrap();
        // One primed block, one bounded queue and one block in the producer's pending send.
        for _ in 0..QUEUED_BLOCKS + 2 {
            produced.recv_timeout(TIMEOUT).unwrap();
        }
        assert!(produced.try_recv().is_err());
        drop(stream);
        assert_eq!(
            produced.recv_timeout(TIMEOUT),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    /// The worker produces gapless Vorbis wraps and drains a one-shot's partial final block.
    #[test]
    fn streamed_blocks_match_the_original_across_wraps_and_eof() {
        use rodio::Decoder;
        use std::io::Cursor;

        let wind = &include_bytes!(
            "../../../../assets/content/assets/horizon/sounds/ambient/wind.ogg"
        )[..];
        let expected: Vec<_> =
            Decoder::new(Cursor::new(wind)).unwrap().collect();
        for looping in [false, true] {
            let input: Box<dyn Source + Send> = if looping {
                Box::new(Decoder::new_looped(Cursor::new(wind)).unwrap())
            } else {
                Box::new(Decoder::new(Cursor::new(wind)).unwrap())
            };
            let stream = StreamedPcm::new(input).unwrap();
            let mut reference = expected.iter().copied().cycle();
            let limit = expected.len() * if looping { 2 } else { 1 };
            let mut received = 0;
            // Drain ready PCM deterministically, independent of the speed of the test's virtual device.
            let blocks = std::iter::once(stream.current).chain(
                std::iter::from_fn(|| stream.queue.recv_timeout(TIMEOUT).ok()),
            );
            for block in blocks {
                for sample in &block.samples[..block.len] {
                    assert_eq!(
                        Some(sample.to_bits()),
                        reference.next().map(f32::to_bits)
                    );
                }
                received += block.len;
                if received >= limit {
                    break;
                }
            }
            if looping {
                assert!(received >= limit);
            } else {
                assert_eq!(received, limit);
                assert!(matches!(
                    stream.queue.recv_timeout(TIMEOUT),
                    Err(RecvTimeoutError::Disconnected)
                ));
            }
        }
    }
}
