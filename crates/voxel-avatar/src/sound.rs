//! Resolves an avatar's sound requests and owns their lifetimes through model swaps.

use bevy::ecs::entity::Entities;
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use voxel_assets::SoundClip;
use voxel_audio::{
    AudioPlayback, PlaybackError, SoundPosition, SoundRequest, SoundSource,
    VoiceId,
};
use voxel_ysm::sound::{PlaySound, SoundAction, SoundId, SoundScope};

use super::AvatarRoot;

/// Voices are attached to the model root, so despawning the model also stops global and looping audio.
#[derive(Component, Default)]
pub(super) struct AvatarSounds {
    clips: Arc<HashMap<String, SoundClip>>,
    playing: Vec<(SoundScope, SoundId, VoiceId)>,
    missing: HashSet<Arc<str>>,
}

impl AvatarSounds {
    /// Maximum simultaneous spatial voices owned by one avatar, across all playback contexts.
    const MAX_VOICES: usize = 32;

    /// Shares this rig's decoded clips while giving the new wearer independent voice IDs.
    pub(super) fn new(clips: &Arc<HashMap<String, SoundClip>>) -> Self {
        Self {
            clips: Arc::clone(clips),
            ..default()
        }
    }

    /// Applies ordered operations after animation sampling and retires expired playback contexts.
    pub(super) fn dispatch(
        mut avatars: Query<'_, '_, (Entity, &mut AvatarRoot, &mut Self)>,
        entities: &Entities,
        mut audio: Option<AudioPlayback<'_, '_>>,
    ) {
        for (entity, mut root, mut sounds) in &mut avatars {
            let mut events = root.animator.drain_sounds();
            let Some(audio) = &mut audio else {
                events.for_each(drop);
                continue;
            };
            sounds.playing.retain(|(scope, _, voice)| {
                if !scope.active() {
                    audio.stop(*voice);
                    return false;
                }
                entities.contains(voice.entity())
            });
            for event in &mut events {
                if !event.scope.active() {
                    continue;
                }
                match event.action {
                    SoundAction::Play(play) => {
                        sounds.play(entity, event.scope, play, audio)
                    },
                    SoundAction::Stop(id) => {
                        if id != SoundId::Number(0.) {
                            sounds.stop(&event.scope, Some(&id), audio);
                        }
                    },
                    SoundAction::StopAll => {
                        sounds.stop(&event.scope, None, audio)
                    },
                }
            }
        }
    }

    /// Resolves local names exactly and delegates explicit namespace IDs to the game's sound bank.
    fn play(
        &mut self,
        owner: Entity,
        scope: SoundScope,
        play: PlaySound,
        audio: &mut AudioPlayback<'_, '_>,
    ) {
        // Named restarts can reuse a slot even at capacity. Reject excess plays before touching the mixer.
        let previous = if play.id == SoundId::Number(0.) {
            None
        } else {
            self.playing
                .iter()
                .position(|(s, id, _)| *s == scope && *id == play.id)
        };
        if previous.is_some() && !play.restart
            || previous.is_none() && self.playing.len() >= Self::MAX_VOICES
        {
            return;
        }
        if self.missing.contains(&play.name) {
            return;
        }
        let source = if play.name.contains(':') {
            play.name.parse().ok().map(SoundSource::Event)
        } else {
            self.clips
                .get(play.name.as_ref())
                .cloned()
                .map(SoundSource::Clip)
        };
        let Some(source) = source else {
            tracing::warn!("avatar {owner} has no sound {}", play.name);
            self.missing.insert(play.name);
            return;
        };
        let request = SoundRequest::builder()
            .source(source)
            .position(SoundPosition::Attached(owner))
            .volume(play.volume)
            .pitch(play.pitch)
            .looping(play.looping)
            .build();
        match audio.play(request) {
            Ok(voice) => {
                // A rejected replacement leaves the original playing.
                if let Some(index) = previous {
                    audio.stop(self.playing.swap_remove(index).2);
                }
                self.playing.push((scope, play.id, voice));
            },
            Err(PlaybackError::UnknownEvent(_)) => {
                self.missing.insert(play.name);
            },
            Err(_) => {}, // The mixer reports the rejected request.
        }
    }

    /// Stops a named voice or every voice, including anonymous ones, in exactly one context.
    fn stop(
        &mut self,
        scope: &SoundScope,
        id: Option<&SoundId>,
        audio: &mut AudioPlayback<'_, '_>,
    ) {
        self.playing.retain(|(s, name, voice)| {
            let matches = s == scope && id.is_none_or(|id| id == name);
            if matches {
                audio.stop(*voice);
            }
            !matches
        });
    }
}
