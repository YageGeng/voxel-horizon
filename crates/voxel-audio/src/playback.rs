//! Turns sound requests into owned Bevy voices and applies the game mix to live sinks.

use bevy::audio::{AudioSinkPlayback, Volume};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use std::sync::Arc;
use typed_builder::TypedBuilder;
use voxel_assets::{SoundBank, SoundClip};
use voxel_core::ResourceLocation;

use crate::binaural::SpatialEmitter;
use crate::source::DrySound;

/// Independent volume buses; music owns a single replaceable track.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SoundBus {
    #[default]
    Effects,
    Ambient,
    Music,
}

/// Unit-range linear faders, multiplied with the per-voice gain.
// A preference change outside audio must not trigger a full live remix.
#[derive(Resource, Clone, Debug, PartialEq, TypedBuilder)]
pub struct SoundMix {
    #[builder(default = 1.)]
    pub master: f32,
    #[builder(default = 1.)]
    pub effects: f32,
    #[builder(default = 1.)]
    pub ambient: f32,
    #[builder(default = 1.)]
    pub music: f32,
}

impl Default for SoundMix {
    /// Starts with unity gain on every bus.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl SoundMix {
    /// Resolves the live gain; invalid fader values mute their channel.
    fn volume(&self, voice: &Voice, level: VoiceVolume) -> Volume {
        let amplitude = voice.gain * level.0;
        let gain = if amplitude.is_finite() {
            amplitude.max(0.)
        } else {
            0.
        };
        let level = match voice.bus {
            SoundBus::Effects => self.effects,
            SoundBus::Ambient => self.ambient,
            SoundBus::Music => self.music,
        };
        let fader = |v: f32| if v.is_finite() { v.clamp(0., 1.) } else { 0. };
        Volume::Linear(fader(self.master) * fader(level) * gain)
    }
}

/// Audio can come from an event in the game pack or a separately owned encoded clip.
#[derive(Clone, Debug)]
pub enum SoundSource {
    Event(ResourceLocation),
    /// Repeated cues can reuse a parsed event while rolling a fresh variant each time.
    SharedEvent(Arc<ResourceLocation>),
    Clip(SoundClip),
}

impl From<ResourceLocation> for SoundSource {
    /// Resolves a namespaced game event when playback begins.
    fn from(id: ResourceLocation) -> Self {
        Self::Event(id)
    }
}

impl From<Arc<ResourceLocation>> for SoundSource {
    /// Preserve shared event identity without allocating new namespace or path strings.
    fn from(id: Arc<ResourceLocation>) -> Self {
        Self::SharedEvent(id)
    }
}

impl From<SoundClip> for SoundSource {
    /// Uses a validated clip directly, including clips owned by future asset types.
    fn from(clip: SoundClip) -> Self {
        Self::Clip(clip)
    }
}

/// A listener-relative voice, a fixed world emitter, or an emitter following its owner's transform.
#[derive(Clone, Copy, Debug, Default)]
pub enum SoundPosition {
    #[default]
    Listener,
    World(Vec3),
    /// A distributed source at a real world position. The caller models its
    /// extent and distance gain; HRTF still tracks both translation and rotation.
    Area(Vec3),
    /// A far-field source has a bearing but negligible parallax. The caller
    /// supplies attenuation, while turning the listener still steers the HRTF.
    Direction(Vec3),
    Attached(Entity),
}

/// Parameters for one playback instance. Volume and speed multiply the chosen event variation.
#[derive(Clone, Debug, TypedBuilder)]
pub struct SoundRequest {
    #[builder(setter(into))]
    pub source: SoundSource,
    #[builder(default)]
    pub bus: SoundBus,
    #[builder(default)]
    pub position: SoundPosition,
    #[builder(default)]
    pub looping: bool,
    #[builder(default = 1.)]
    pub volume: f32,
    #[builder(default = 1.)]
    pub pitch: f32,
}

/// Per-instance linear level. Animating it preserves the source event's gain
/// and the player's master and bus faders without restarting a looping clip.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct VoiceVolume(pub f32);

/// A voice returned by the mixer. It can be stopped after its clip or owner has disappeared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceId(Entity);

impl VoiceId {
    /// Returns the Bevy entity while this playback instance is alive.
    #[must_use]
    pub fn entity(self) -> Entity {
        self.0
    }
}

/// Reasons a request could not start.
#[derive(Debug, thiserror::Error)]
pub enum PlaybackError {
    #[error("unknown sound event {0}")]
    UnknownEvent(ResourceLocation),
    #[error("the sound clip is no longer loaded")]
    MissingClip,
    #[error("invalid sound gain, pitch or position")]
    InvalidParameters,
    #[error("the sound emitter {0:?} no longer exists")]
    MissingEmitter(Entity),
}

/// Playback entry point for gameplay and background audio.
#[derive(SystemParam, TypedBuilder)]
pub struct AudioPlayback<'w, 's> {
    commands: Commands<'w, 's>,
    bank: Res<'w, SoundBank>,
    sources: Res<'w, Assets<AudioSource>>,
    mix: Res<'w, SoundMix>,
}

impl AudioPlayback<'_, '_> {
    /// Starts a voice. A valid music request replaces the previous track, including within a frame.
    pub fn play(
        &mut self,
        request: SoundRequest,
    ) -> Result<VoiceId, PlaybackError> {
        // Shared and one-off IDs use the same weighted selection and error path.
        let select = |id: &ResourceLocation| {
            self.bank
                .select(id)
                .map(|variant| {
                    (
                        &variant.clip,
                        variant.volume,
                        variant.pitch * request.pitch,
                    )
                })
                .ok_or_else(|| {
                    tracing::warn!("unknown sound event {id}");
                    PlaybackError::UnknownEvent(id.clone())
                })
        };
        let (clip, gain, speed) = match &request.source {
            SoundSource::Event(id) => select(id)?,
            SoundSource::SharedEvent(id) => select(id)?,
            SoundSource::Clip(clip) => (clip, 1., request.pitch),
        };
        let Some(source) = self.sources.get(clip.handle()) else {
            tracing::warn!(
                "cannot start missing sound clip {:?}",
                clip.handle().id()
            );
            return Err(PlaybackError::MissingClip);
        };
        if !(gain * request.volume).is_finite()
            || request.volume < 0.
            || gain < 0.
            || !speed.is_finite()
            || speed <= 0.
            || matches!(request.position, SoundPosition::World(p) | SoundPosition::Area(p) if !p.is_finite())
            || matches!(request.position, SoundPosition::Direction(v) if v.try_normalize().is_none())
        {
            tracing::warn!(
                "invalid playback parameters for clip {:?}",
                clip.handle().id()
            );
            return Err(PlaybackError::InvalidParameters);
        }
        if let SoundPosition::Attached(owner) = request.position
            && self.commands.get_entity(owner).is_err()
        {
            tracing::debug!("sound emitter {owner:?} has disappeared");
            return Err(PlaybackError::MissingEmitter(owner));
        }
        let voice = Voice {
            bus: request.bus,
            gain,
        };
        let transform = match request.position {
            // Area voices retain a world transform so a moving listener hears parallax.
            SoundPosition::World(p) | SoundPosition::Area(p) => {
                Transform::from_translation(p)
            },
            _ => Transform::IDENTITY,
        };
        let level = VoiceVolume(request.volume);
        let volume = self.mix.volume(&voice, level);
        let dry = DrySound::new(clip, source, request.looping);
        let mut entity = self.commands.spawn((voice, level, transform));
        if matches!(request.position, SoundPosition::Listener) {
            // Create the asset with the voice's deferred command so sound producers can run concurrently.
            entity.queue(move |mut entity: EntityWorldMut<'_>| {
                let sound = entity.world_scope(|world| {
                    world.resource_mut::<Assets<DrySound>>().add(dry)
                });
                entity.insert((
                    AudioPlayer(sound),
                    PlaybackSettings::DESPAWN
                        .with_volume(volume)
                        .with_speed(speed),
                    PendingOutput,
                ));
            });
        } else {
            // The HRTF source emits stereo and loops the dry clip before convolution.
            entity.insert((
                SpatialEmitter {
                    dry,
                    pitch: speed,
                    // Keep the attenuation policy while the transform moves.
                    position: request.position,
                },
                PlaybackSettings::DESPAWN.with_volume(volume),
            ));
        }
        let id = entity.id();
        let id = VoiceId(id);
        if let SoundPosition::Attached(owner) = request.position {
            // Resolve ownership after earlier commands, including despawns from the same frame.
            self.commands.queue(move |world: &mut World| {
                if world.get_entity(owner).is_ok() {
                    world.entity_mut(id.0).insert(ChildOf(owner));
                } else {
                    world.despawn(id.0);
                }
            });
        }
        if request.bus == SoundBus::Music {
            // Commit only surviving requests, in command order, without serializing sound producers.
            self.commands.queue(move |world: &mut World| {
                if world.get_entity(id.0).is_ok() {
                    MusicTrack::replace(world, Some(id));
                }
            });
        }
        Ok(id)
    }

    /// Stops one effect, ambient loop or track; a finished instance is harmless.
    pub fn stop(&mut self, voice: VoiceId) {
        self.commands.entity(voice.0).try_despawn();
    }

    /// Stops the current music while other buses continue playing.
    pub fn stop_music(&mut self) {
        self.commands
            .queue(|world: &mut World| MusicTrack::replace(world, None));
    }
}

#[derive(Resource, Default)]
pub(crate) struct MusicTrack(Option<VoiceId>);

impl MusicTrack {
    /// Releases the outgoing track after updating ownership so its removal cannot clear a replacement.
    fn replace(world: &mut World, next: Option<VoiceId>) {
        let previous =
            std::mem::replace(&mut world.resource_mut::<Self>().0, next);
        if let Some(id) = previous {
            world.despawn(id.0);
        }
    }

    /// Releases the current music ID on natural completion, explicit stop or world teardown.
    pub(crate) fn removed(
        event: On<'_, '_, Remove<Voice>>,
        mut music: ResMut<'_, Self>,
    ) {
        if music.0 == Some(VoiceId(event.entity)) {
            music.0 = None;
        }
    }
}

/// A resolved voice stores its original gain so repeated mix changes never compound.
#[derive(Component)]
pub(crate) struct Voice {
    bus: SoundBus,
    gain: f32,
}

/// Marks a voice until the backend has had a full PostUpdate to attach its sink.
#[derive(Component)]
pub(crate) struct PendingOutput;

impl Voice {
    /// Applies bus changes to pending settings and the stereo sink for both dry and binaural audio.
    pub(crate) fn remix(
        mix: Res<'_, SoundMix>,
        global: Option<Res<'_, GlobalVolume>>,
        mut voices: Query<
            '_,
            '_,
            (
                &Self,
                Ref<'_, VoiceVolume>,
                &mut PlaybackSettings,
                Option<&mut AudioSink>,
            ),
        >,
    ) {
        let all =
            mix.is_changed() || global.as_ref().is_some_and(|v| v.is_changed());
        let global = global.as_deref().copied().unwrap_or_default().volume;
        for (voice, level, mut settings, sink) in &mut voices {
            if !all && !level.is_changed() {
                continue;
            }
            settings.volume = mix.volume(voice, *level);
            if let Some(mut sink) = sink {
                sink.set_volume(settings.volume * global);
            }
        }
    }

    /// Drops unplayable voices when no device is available, including loops that would otherwise accumulate.
    pub(crate) fn confirm_output(
        mut commands: Commands<'_, '_>,
        mut warned: Local<'_, bool>,
        pending: Query<
            '_,
            '_,
            (Entity, Ref<'_, PendingOutput>, Has<AudioSink>),
        >,
    ) {
        for (id, pending, playing) in &pending {
            if playing {
                commands.entity(id).remove::<PendingOutput>();
            } else if !pending.is_added() {
                if !*warned {
                    tracing::warn!(
                        "audio output unavailable; discarding unstarted game voices"
                    );
                    *warned = true;
                }
                commands.entity(id).try_despawn();
            }
        }
    }

    /// Ends world-owned audio when gameplay exits, including persistent ambient loops.
    pub(crate) fn stop_all(
        mut commands: Commands<'_, '_>,
        voices: Query<'_, '_, Entity, With<Self>>,
    ) {
        for id in &voices {
            commands.entity(id).try_despawn();
        }
    }
}
