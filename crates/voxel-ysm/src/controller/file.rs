//! Bedrock controller documents before state names and Molang conditions are resolved.

use std::collections::BTreeMap;

use indexmap::IndexMap;
use serde::Deserialize;
use serde::de::IgnoredAny;
use typed_builder::TypedBuilder;

use super::layer::Transition;
use crate::bedrock::{
    Array, Effects, Entry, Object, TimeMap, deserialize_record,
};

/// Controller names are model-defined and later files may replace earlier definitions.
#[derive(Default)]
pub(super) struct ControllerFile {
    pub animation_controllers: BTreeMap<String, Object<ControllerDef>>,
}

deserialize_record!(
    ControllerFile,
    map {
        animation_controllers: map.next_value::<Object<_>>()?.0,
    }
);

/// States retain declaration order so transitions can resolve to stable indices.
#[derive(Default)]
pub(super) struct ControllerDef {
    pub initial_state: Option<String>,
    pub states: IndexMap<String, Object<StateDef>>,
}

deserialize_record!(
    ControllerDef,
    map {
        initial_state: map.next_value::<Entry<_>>()?.into_option(),
        states: map.next_value::<Object<_>>()?.0,
    }
);

/// Each state list accepts or skips its own entries independently of its siblings.
#[derive(TypedBuilder)]
#[builder(field_defaults(default))]
pub(super) struct StateDef {
    pub animations: Vec<AnimationRef>,
    /// First matching transition wins in authored order.
    pub transitions: Vec<Object<IndexMap<String, Condition>>>,
    pub on_entry: Vec<Entry<String>>,
    pub on_exit: Vec<Entry<String>>,
    pub sound_effects: Effects,
    pub blend_transition: Blend,
}

deserialize_record!(
    StateDef,
    map {
        animations: map.next_value::<Array<_>>()?.0,
        transitions: map.next_value::<Array<_>>()?.0,
        on_entry: map.next_value::<Array<_>>()?.0,
        on_exit: map.next_value::<Array<_>>()?.0,
        sound_effects: map.next_value()?,
        blend_transition: map.next_value()?,
    }
);

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum AnimationRef {
    Name(String),
    Conditional(IndexMap<String, Condition>),
    Invalid(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Condition {
    Expression(String),
    Boolean(bool),
    Number(f32),
    Invalid(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Blend {
    Seconds(f32),
    Curve(TimeMap<Entry<f32>>),
    Invalid(IgnoredAny),
}

impl Default for Blend {
    /// An omitted transition switches instantly.
    fn default() -> Self {
        Self::Seconds(0.)
    }
}

impl From<&Blend> for Transition {
    /// Sorts numeric curve times while retaining the order of equal authored times.
    fn from(blend: &Blend) -> Self {
        match blend {
            Blend::Seconds(seconds) => Self::from(*seconds),
            Blend::Invalid(_) => Self::Instant,
            Blend::Curve(curve) => {
                let mut points: Vec<_> = curve
                    .entries
                    .values()
                    .filter_map(|(time, weight)| {
                        let Entry::Known(weight) = weight else {
                            return None;
                        };
                        Some((*time, *weight))
                    })
                    .collect();
                points.sort_by(|a, b| a.0.total_cmp(&b.0));
                if points.len() < 2 {
                    Self::Instant
                } else {
                    Self::Curve(points.into())
                }
            },
        }
    }
}

impl Default for StateDef {
    /// Uses the format defaults for fields that are absent from the authored object.
    fn default() -> Self {
        Self::builder().build()
    }
}
