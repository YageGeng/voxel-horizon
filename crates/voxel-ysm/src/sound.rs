//! Sound requests produced by a model. Playback is owned by the host, scoped to this avatar.

use std::sync::{Arc, Weak};
use typed_builder::TypedBuilder;

use crate::molang::{Env, Value};

/// A global voice lives with its avatar; a local voice lives with its state or animation iteration.
#[derive(Clone, Debug, Default)]
pub struct SoundScope(Option<Weak<()>>);

impl SoundScope {
    /// Whether the animation or controller state that started this sound still exists.
    pub fn active(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|owner| owner.strong_count() != 0)
    }
}

impl PartialEq for SoundScope {
    /// Contexts compare by instance identity, even when they play the same named animation.
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.ptr_eq(b),
            (None, None) => true,
            _ => false,
        }
    }
}
impl Eq for SoundScope {}

/// Numeric and textual Molang instance IDs are distinct. Zero denotes an anonymous voice.
#[derive(Clone, Debug, PartialEq)]
pub enum SoundId {
    Number(f32),
    Name(Arc<str>),
}

impl SoundId {
    /// Converts a valid Molang identifier, rejecting negative and non-finite numbers.
    pub(crate) fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Text(id) => Some(Self::Name(Arc::clone(id))),
            Value::Number(n) if n.is_finite() && *n >= 0. => {
                Some(Self::Number(*n))
            },
            _ => None,
        }
    }
}

/// One model sound to resolve on the game side.
#[derive(Debug, TypedBuilder)]
pub struct PlaySound {
    pub id: SoundId,
    pub name: Arc<str>,
    #[builder(default)]
    pub restart: bool,
    #[builder(default)]
    pub looping: bool,
    #[builder(default = 1.)]
    pub volume: f32,
    #[builder(default = 1.)]
    pub pitch: f32,
}

/// Ordered operations; stops operate only on their target context.
#[derive(Debug)]
pub enum SoundAction {
    Play(PlaySound),
    Stop(SoundId),
    StopAll,
}

/// One ordered change requested by an avatar.
#[derive(Debug)]
pub struct SoundEvent {
    pub scope: SoundScope,
    pub action: SoundAction,
}

impl Env<'_> {
    /// Selects the current context, allocating its identity only for consumers listening for sounds.
    pub(crate) fn sound_context(&mut self, owner: &mut Option<Arc<()>>) {
        if self.sounds.is_some() {
            self.sound_scope = SoundScope(Some(Arc::downgrade(
                owner.get_or_insert_with(|| Arc::new(())),
            )));
        }
    }

    /// Sends an operation to the host, optionally targeting the avatar-global context.
    pub(crate) fn emit_sound(&mut self, action: SoundAction, global: bool) {
        if let Some(events) = &mut self.sounds {
            events.push(SoundEvent {
                scope: if global {
                    SoundScope::default()
                } else {
                    self.sound_scope.clone()
                },
                action,
            });
        }
    }
}
