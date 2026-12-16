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
use voxel_player::{MovementCue, MovementSounds};
use voxel_ysm::sound::{PlaySound, SoundAction, SoundId, SoundScope};

use super::{AvatarOwner, AvatarRoot, HasAvatar};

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
        mut avatars: Query<
            '_,
            '_,
            (Entity, &AvatarOwner, &mut AvatarRoot, &mut Self),
        >,
        mut wearers: Query<'_, '_, (&mut MovementSounds, Ref<'_, HasAvatar>)>,
        time: Res<'_, Time<Real>>,
        entities: &Entities,
        mut audio: Option<AudioPlayback<'_, '_>>,
    ) {
        let now = time.elapsed();
        for (entity, owner, mut root, mut sounds) in &mut avatars {
            // Texture and rig replacements both retire the old model's suppression window.
            let mut movement =
                wearers.get_mut(owner.0).ok().map(|(mut cues, worn)| {
                    if worn.is_changed() {
                        *cues = MovementSounds::default();
                    }
                    cues
                });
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
                        let cue = Self::movement(&play.name);
                        if let (Some(kind), Some(cues)) = (cue, &movement)
                            && cues.recent(kind, now)
                        {
                            continue;
                        }
                        // A missing clip or refused restart must not suppress a real footfall.
                        if sounds.play(entity, event.scope, play, audio)
                            && let (Some(kind), Some(cues)) =
                                (cue, &mut movement)
                        {
                            cues.record(kind, now);
                        }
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

    /// Recognize only explicit movement names and the shipped material event family.
    fn movement(name: &str) -> Option<MovementCue> {
        let name = name
            .rsplit_once('_')
            .filter(|(_, suffix)| {
                !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_digit())
            })
            .map_or(name, |(base, _)| base);
        let leaf = name.rsplit(['/', ':', '.']).next()?;
        let action = name
            .strip_prefix("horizon:")
            .unwrap_or(name)
            .strip_prefix("material.")
            .and_then(|tail| tail.split_once('.'))
            .filter(|(_, surface)| {
                matches!(*surface, "wood" | "stone" | "earth" | "snow")
            })
            .map_or(leaf, |(action, _)| action);
        match action {
            "step" | "footstep" => Some(MovementCue::Step),
            "land" => Some(MovementCue::Land),
            _ => None,
        }
    }

    /// Resolves local names exactly and delegates explicit namespace IDs to the game's sound bank.
    fn play(
        &mut self,
        owner: Entity,
        scope: SoundScope,
        play: PlaySound,
        audio: &mut AudioPlayback<'_, '_>,
    ) -> bool {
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
            return false;
        }
        if self.missing.contains(&play.name) {
            return false;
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
            return false;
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
                true
            },
            Err(PlaybackError::UnknownEvent(_)) => {
                self.missing.insert(play.name);
                false
            },
            Err(_) => false, // The mixer reports the rejected request.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Recognize explicit contact cues without treating arbitrary model voice lines as steps.
    #[test]
    fn only_named_contacts_participate_in_movement_deduplication() {
        for name in [
            "step",
            "footstep_01",
            "boots/step_2",
            "pack:walk.footstep",
            "horizon:material.step.earth",
        ] {
            assert_eq!(AvatarSounds::movement(name), Some(MovementCue::Step));
        }
        for name in ["land", "action/land_11", "horizon:material.land.snow"] {
            assert_eq!(AvatarSounds::movement(name), Some(MovementCue::Land));
        }
        for name in [
            "step_back",
            "land_",
            "footsteps",
            "grass",
            "horizon:material.hit.wood",
            "other:material.step.wood",
        ] {
            assert_eq!(AvatarSounds::movement(name), None);
        }
    }
}
