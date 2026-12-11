//! The authored shapes of Bedrock animations, before skeleton lookup and Molang compilation.

mod channel;

use std::borrow::Cow;

use indexmap::IndexMap;
use serde::Deserialize;
use serde::de::IgnoredAny;
use typed_builder::TypedBuilder;

use super::LoopMode;
use crate::bedrock::{
    Effects, Entry, Object, OneOrMany, OptionalObject, TimeMap,
    deserialize_record,
};
pub(super) use channel::{
    Axis, ChannelDef, ChannelObject, Interpolation, Key, KeyFields, Vector,
};

/// A format-versioned animation document; the animations object itself is required.
#[derive(Default)]
pub(super) struct AnimationFile {
    pub animations: Option<IndexMap<String, Object<AnimationDef>>>,
}

deserialize_record!(
    AnimationFile,
    map {
        animations: map.next_value::<OptionalObject<_>>()?.0,
    }
);

/// The author-facing fields of a clip, before resolving tracks against a skeleton.
#[derive(TypedBuilder)]
#[builder(field_defaults(default))]
pub(super) struct AnimationDef {
    /// Normalized from the boolean or textual `loop` field.
    pub loop_mode: LoopMode,
    pub animation_length: f32,
    pub bones: IndexMap<String, Object<BoneChannels>>,
    pub timeline: TimeMap<OneOrMany<Entry<String>>>,
    pub sound_effects: TimeMap<Effects>,
    #[builder(default)]
    pub blend_weight: Option<Axis>,
}

deserialize_record!(
    AnimationDef,
    map {
        #[serde(rename = "loop")]
        loop_mode: map.next_value::<ModeValue<'_>>()?.into(),
        animation_length: map
            .next_value::<Entry<_>>()?
            .into_option()
            .unwrap_or_default(),
        bones: map.next_value::<Object<_>>()?.0,
        timeline: map.next_value::<Object<_>>()?.0,
        sound_effects: map.next_value::<Object<_>>()?.0,
        blend_weight: Some(map.next_value()?),
    }
);

/// Bedrock spells its modes as scalars. Object tags are unsupported; escaped strings
/// may need owned text while ordinary mode names borrow directly from the JSON input.
#[derive(Deserialize)]
#[serde(untagged)]
enum ModeValue<'a> {
    Boolean(bool),
    Name(#[serde(borrow)] Cow<'a, str>),
    Invalid(IgnoredAny),
}

impl From<ModeValue<'_>> for LoopMode {
    /// Accepts the legacy textual true along with the named and boolean loop modes.
    fn from(mode: ModeValue<'_>) -> Self {
        match mode {
            ModeValue::Boolean(true) => Self::Loop,
            ModeValue::Name(name) => match name.as_ref() {
                "true" | "loop" => Self::Loop,
                "hold_on_last_frame" => Self::Hold,
                _ => Self::Once,
            },
            ModeValue::Boolean(false) | ModeValue::Invalid(_) => Self::Once,
        }
    }
}

/// Each property is absent or carries one complete authored channel.
#[derive(Default)]
pub(super) struct BoneChannels {
    pub rotation: Option<ChannelDef>,
    pub position: Option<ChannelDef>,
    pub scale: Option<ChannelDef>,
}

deserialize_record!(
    BoneChannels,
    map {
        rotation: Some(map.next_value()?),
        position: Some(map.next_value()?),
        scale: Some(map.next_value()?),
    }
);

impl Default for AnimationDef {
    /// Uses the format defaults for fields that are absent from the authored object.
    fn default() -> Self {
        Self::builder().build()
    }
}
