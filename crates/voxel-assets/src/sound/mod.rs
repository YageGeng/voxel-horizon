//! Named sound events assembled from each namespace's sounds.json and Ogg files.

mod opus;

use opus::OpusStream;
use rodio::Source;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::Cursor;
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::{Arc, Weak};

use bevy::prelude::*;
use lewton::{inside_ogg::OggStreamReader, samples::InterleavedSamples};
use rodio::buffer::SamplesBuffer;
use serde::Deserialize;
use typed_builder::TypedBuilder;
use voxel_block::ResourceLocation;

use crate::ContentError;

/// All events in one sounds.json; bare clip names are relative to this namespace.
pub(crate) type SoundFile = BTreeMap<String, EventFile>;

#[derive(Deserialize)]
pub(crate) struct EventFile {
    sounds: Vec<VariantFile>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum VariantFile {
    Name(String),
    Clip(ClipFile),
}

/// Per-variant overrides with the defaults used by a plain filename.
#[derive(Deserialize, TypedBuilder)]
#[serde(default)]
struct ClipFile {
    name: String,
    #[builder(default = NonZeroU32::MIN)]
    weight: NonZeroU32,
    #[builder(default = 1.)]
    volume: f32,
    #[builder(default = 1.)]
    pitch: f32,
    #[builder(default = "file".into())]
    #[serde(rename = "type")]
    kind: String,
}

impl Default for ClipFile {
    /// Default file variant with unit weight, volume and pitch.
    fn default() -> Self {
        Self::builder().name(String::new()).build()
    }
}

/// A clip must contain a readable Ogg audio stream with at least one audio frame.
#[derive(Debug, thiserror::Error)]
pub enum SoundClipError {
    #[error(transparent)]
    Decode(#[from] lewton::VorbisError),
    #[error("Ogg stream contains no samples")]
    Empty,
    #[error(transparent)]
    Opus(#[from] opus_pure::Error),
}

/// A validated Ogg clip. Short clips share immutable PCM with independent playback cursors.
#[derive(Clone)]
pub struct SoundClip {
    handle: Handle<AudioSource>,
    cached: Option<CachedSamples>,
}

/// Associates shared PCM with the exact version of the encoded asset it was decoded from.
#[derive(Clone)]
struct CachedSamples {
    encoded: Weak<[u8]>,
    pcm: SamplesBuffer,
}

impl fmt::Debug for SoundClip {
    /// Identifies the asset in request diagnostics without formatting its PCM.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SoundClip").field(&self.handle).finish()
    }
}

impl SoundClip {
    /// Validates a dynamically supplied clip before registering its bytes for playback.
    pub fn from_bytes(
        bytes: Arc<[u8]>,
        assets: &mut Assets<AudioSource>,
    ) -> Result<Self, SoundClipError> {
        Ok(PreparedSound::from_bytes(bytes)?.register(assets))
    }

    /// Retains a sound already loaded by the asset server after checking the same decoder.
    pub(crate) fn loaded(
        handle: Handle<AudioSource>,
        source: &AudioSource,
    ) -> Result<Self, SoundClipError> {
        Ok(Self {
            handle,
            cached: Self::prepare(source)?,
        })
    }

    /// Keeps at most 256 KiB of decoded interleaved samples per clip, independent of encoding bitrate.
    fn prepare(
        source: &AudioSource,
    ) -> Result<Option<CachedSamples>, SoundClipError> {
        const MAX_SAMPLES: usize = 64 * 1024;
        if OpusStream::recognizes(source) {
            let mut decoder = OpusStream::new(source.clone(), false)?;
            let mut pcm = Vec::new();
            while let Some(packet) = decoder.packet()? {
                if pcm.len() + packet.len() > MAX_SAMPLES {
                    return Ok(None);
                }
                pcm.extend_from_slice(packet);
            }
            if pcm.is_empty() {
                return Err(SoundClipError::Empty);
            }
            return Ok(Some(CachedSamples {
                encoded: Arc::downgrade(&source.bytes),
                pcm: SamplesBuffer::new(
                    decoder.channels(),
                    decoder.sample_rate(),
                    pcm,
                ),
            }));
        }
        let mut decoder = OggStreamReader::new(Cursor::new(source.as_ref()))?;
        let channels = decoder.ident_hdr.audio_channels;
        let rate = decoder.ident_hdr.audio_sample_rate;
        let mut pcm = Vec::new();
        while let Some(packet) =
            decoder.read_dec_packet_generic::<InterleavedSamples<f32>>()?
        {
            // A Vorbis priming packet can legitimately contain no frames.
            if packet.samples.is_empty() {
                continue;
            }
            // Long clips and chained streams with a changing format use the streaming decoder.
            if pcm.len() + packet.samples.len() > MAX_SAMPLES
                || decoder.ident_hdr.audio_channels != channels
                || decoder.ident_hdr.audio_sample_rate != rate
            {
                return Ok(None);
            }
            pcm.extend(packet.samples);
        }
        if pcm.is_empty() {
            return Err(SoundClipError::Empty);
        }
        let samples = SamplesBuffer::new(
            NonZeroU16::new(channels.into())
                .expect("validated Vorbis channel count"),
            NonZeroU32::new(rate).expect("validated Vorbis sample rate"),
            pcm,
        );
        Ok(Some(CachedSamples {
            encoded: Arc::downgrade(&source.bytes),
            pcm: samples,
        }))
    }

    /// Exposes the shared PCM template only while the asset still has its validated bytes.
    #[must_use]
    pub fn cached_samples(
        &self,
        source: &AudioSource,
    ) -> Option<&SamplesBuffer> {
        let cached = self.cached.as_ref()?;
        std::ptr::addr_eq(cached.encoded.as_ptr(), Arc::as_ptr(&source.bytes))
            .then_some(&cached.pcm)
    }

    /// The native audio source retained by this clip.
    #[must_use]
    pub fn handle(&self) -> &Handle<AudioSource> {
        &self.handle
    }
}

/// Validated audio prepared by a background loader, ready to register in the world's asset store.
pub struct PreparedSound {
    source: AudioSource,
    cached: Option<CachedSamples>,
}

impl PreparedSound {
    /// Validates the encoded audio and caches short clips without borrowing the game world.
    pub fn from_bytes(bytes: Arc<[u8]>) -> Result<Self, SoundClipError> {
        let source = AudioSource { bytes };
        let cached = SoundClip::prepare(&source).inspect_err(|error| {
            tracing::warn!("cannot prepare sound clip: {error}")
        })?;
        Ok(Self { source, cached })
    }

    /// Transfers the prepared data to the game world without decoding again.
    pub fn register(self, assets: &mut Assets<AudioSource>) -> SoundClip {
        SoundClip {
            handle: assets.add(self.source),
            cached: self.cached,
        }
    }

    /// Opens the codec recorded in an Ogg stream for bounded read-ahead playback.
    pub fn stream(
        source: &AudioSource,
        looping: bool,
    ) -> Result<Box<dyn Source + Send>, Box<dyn std::error::Error>> {
        if OpusStream::recognizes(source) {
            return Ok(Box::new(OpusStream::new(source.clone(), looping)?));
        }
        let bytes = Cursor::new(source.clone());
        if looping {
            Ok(Box::new(rodio::Decoder::new_looped(bytes)?))
        } else {
            Ok(Box::new(rodio::Decoder::new(bytes)?))
        }
    }
}

/// One resolved variation of a named event.
#[derive(Debug, TypedBuilder)]
pub struct SoundVariant {
    /// Keeps the encoded clip alive after the content folder handle is released.
    pub clip: SoundClip,
    /// Linear multiplier applied before the channel mix.
    pub volume: f32,
    /// Playback speed multiplier.
    pub pitch: f32,
    /// Exclusive upper bound in the event's weighted draw.
    end: u64,
}

/// The loaded game's sound events, independent of the presence of an output device.
#[derive(Debug, Default, Resource)]
pub struct SoundBank(HashMap<ResourceLocation, Vec<SoundVariant>>);

impl SoundBank {
    /// Resolves pack references once; missing clips and invalid events identify their manifest.
    pub(crate) fn from_files(
        files: BTreeMap<ResourceLocation, SoundFile>,
        clips: &BTreeMap<ResourceLocation, SoundClip>,
    ) -> Result<Self, ContentError> {
        let mut bank = Self::default();
        for (file, events) in files {
            let namespace = file.namespace();
            for (name, event) in events {
                let invalid = |reason: String| ContentError::Load {
                    path: format!("content/assets/{namespace}/sounds.json"),
                    reason: format!("event {name}: {reason}"),
                };
                let id = ResourceLocation::new(namespace, &name)
                    .map_err(|e| invalid(e.to_string()))?;
                if event.sounds.is_empty() {
                    return Err(invalid("no sound variants".into()));
                }
                let mut end = 0;
                let mut variants = Vec::with_capacity(event.sounds.len());
                for entry in event.sounds {
                    let clip = match entry {
                        VariantFile::Name(name) => {
                            ClipFile::builder().name(name).build()
                        },
                        VariantFile::Clip(clip) => clip,
                    };
                    if clip.kind != "file"
                        || !clip.volume.is_finite()
                        || clip.volume < 0.
                        || !clip.pitch.is_finite()
                        || clip.pitch <= 0.
                    {
                        return Err(invalid(format!(
                            "invalid type, volume or pitch on {}",
                            clip.name
                        )));
                    }
                    let key = if clip.name.contains(':') {
                        clip.name.parse()
                    } else {
                        ResourceLocation::new(namespace, &clip.name)
                    }
                    .map_err(|e| invalid(e.to_string()))?;
                    let handle = clips.get(&key).ok_or_else(|| {
                        invalid(format!("missing Ogg clip {key}"))
                    })?;
                    end += u64::from(clip.weight.get());
                    variants.push(
                        SoundVariant::builder()
                            .clip(handle.clone())
                            .volume(clip.volume)
                            .pitch(clip.pitch)
                            .end(end)
                            .build(),
                    );
                }
                bank.0.insert(id, variants);
            }
        }
        tracing::info!(
            "loaded {} sound events from {} clips",
            bank.0.len(),
            clips.len()
        );
        Ok(bank)
    }

    /// Selects one clip by its relative weight; an unknown event has no variants.
    #[must_use]
    pub fn select(&self, id: &ResourceLocation) -> Option<&SoundVariant> {
        let variants = self.0.get(id)?;
        let draw = fastrand::u64(..variants.last()?.end);
        variants.get(variants.partition_point(|v| v.end <= draw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode every material variant through the game cache, independently of random selection.
    #[test]
    fn shipped_material_clips_match_the_manifest_and_envelopes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content/assets/horizon");
        let manifest: SoundFile = serde_json::from_slice(
            &std::fs::read(root.join("sounds.json")).unwrap(),
        )
        .unwrap();
        let mut assets = Assets::<AudioSource>::default();
        let mut count = 0;
        for (action, ms, gain) in [
            ("step", 155, 0.42),
            ("land", 245, 0.62),
            ("hit", 105, 0.30),
            ("break", 285, 0.68),
            ("place", 175, 0.53),
        ] {
            for material in ["wood", "stone", "earth", "snow"] {
                let event = format!("material.{action}.{material}");
                let files = &manifest.get(&event).expect(&event).sounds;
                assert_eq!(files.len(), 2);
                for (index, file) in files.iter().enumerate() {
                    let VariantFile::Clip(variant) = file else {
                        unreachable!("material events require explicit gains")
                    };
                    let name = format!(
                        "material/{material}/{action}_{:02}",
                        index + 1
                    );
                    assert_eq!(variant.name, name);
                    assert_eq!(variant.weight.get(), 1);
                    assert!((variant.volume - gain).abs() < f32::EPSILON);
                    assert!((variant.pitch - 1.).abs() < f32::EPSILON);
                    let bytes =
                        std::fs::read(root.join(format!("sounds/{name}.ogg")))
                            .unwrap();
                    let clip =
                        SoundClip::from_bytes(Arc::from(bytes), &mut assets)
                            .unwrap();
                    let cached = clip
                        .cached_samples(assets.get(clip.handle()).unwrap())
                        .unwrap();
                    assert_eq!(cached.channels().get(), 1);
                    assert_eq!(cached.sample_rate().get(), 24_000);
                    let samples: Vec<_> = cached.clone().collect();
                    assert_eq!(samples.len(), ms * 24, "{name}");
                    let peak =
                        samples.iter().map(|s| s.abs()).fold(0., f32::max);
                    assert!((0.1..1.).contains(&peak), "{name} peak {peak}");
                    assert!(
                        samples.iter().sum::<f32>().abs()
                            / (samples.len() as f32)
                            < 0.01
                    );
                    assert!(
                        samples.last().unwrap().abs() < 0.01,
                        "{name} has an abrupt tail"
                    );
                    count += samples.len();
                }
            }
        }
        assert_eq!(count, 185_280);
    }

    /// Local names inherit the manifest namespace and explicit names cross namespaces.
    #[test]
    fn variants_resolve_names_weights_and_defaults() {
        let mut assets = Assets::<AudioSource>::default();
        let bytes = &include_bytes!(
            "../../../../assets/content/assets/horizon/sounds/ui/chime.ogg"
        )[..];
        let clip =
            SoundClip::from_bytes(Arc::from(bytes), &mut assets).unwrap();
        let clips = BTreeMap::from([
            ("pack:chime".parse().unwrap(), clip.clone()),
            ("shared:bell".parse().unwrap(), clip),
        ]);
        let manifest = serde_json::from_str(r#"{"ui.click":{"sounds":["chime",{"name":"shared:bell","weight":3,"volume":0.25,"pitch":2}]}}"#).unwrap();
        let bank = SoundBank::from_files(
            BTreeMap::from([("pack:sounds".parse().unwrap(), manifest)]),
            &clips,
        )
        .unwrap();
        let variants =
            &bank.0[&"pack:ui.click".parse::<ResourceLocation>().unwrap()];
        assert_eq!((variants[0].end, variants[1].end), (1, 4));
        assert!((variants[0].volume - 1.).abs() < f32::EPSILON);
        assert!((variants[1].volume - 0.25).abs() < f32::EPSILON);
        assert!((variants[1].pitch - 2.).abs() < f32::EPSILON);
    }

    /// Invalid pack entries name their event and corrupt bytes never enter the asset store.
    #[test]
    fn invalid_sounds_fail_during_loading() {
        for (entry, message) in [
            ("[]", "no sound variants"),
            (r#"["missing"]"#, "missing Ogg clip pack:missing"),
            (r#"[{"name":"clip","pitch":0}]"#, "pitch"),
        ] {
            let manifest = serde_json::from_str(&format!(
                r#"{{"event":{{"sounds":{entry}}}}}"#
            ))
            .unwrap();
            let error = SoundBank::from_files(
                BTreeMap::from([("pack:sounds".parse().unwrap(), manifest)]),
                &BTreeMap::new(),
            )
            .unwrap_err()
            .to_string();
            assert!(
                error.contains("pack/sounds.json")
                    && error.contains("event")
                    && error.contains(message),
                "{error}"
            );
        }
        let mut assets = Assets::<AudioSource>::default();
        let error =
            SoundClip::from_bytes(Arc::from(&b"invalid"[..]), &mut assets)
                .unwrap_err();
        assert!(matches!(error, SoundClipError::Decode(_)));
        assert!(assets.is_empty());
    }
}
