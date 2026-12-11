//! Bedrock channel and keyframe shapes, decoded by JSON kind in a single pass.

use std::fmt;
use std::marker::PhantomData;

use serde::de::{
    IgnoredAny, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer,
};
use serde::{Deserialize, Deserializer};
use typed_builder::TypedBuilder;

use super::ModeValue;
use crate::bedrock::TimeMap;

#[derive(Deserialize)]
#[serde(untagged)]
pub(in crate::animation) enum Axis {
    Number(f32),
    Expression(String),
    Invalid(IgnoredAny),
}

impl Default for Axis {
    /// An unsupported axis reads zero.
    fn default() -> Self {
        Self::Number(0.)
    }
}

/// Keyframe vectors broadcast a single axis or carry one value for each component.
pub(in crate::animation) enum Vector {
    Axes([Axis; 3]),
    Uniform(Axis),
}

impl Default for Vector {
    /// A malformed vector reads zero on all axes.
    fn default() -> Self {
        Self::Uniform(Axis::default())
    }
}

/// Scalars and arrays have identical meanings in a channel, a timed key and a pre/post value.
/// Only the object shape differs between those positions.
pub(in crate::animation) enum VectorOrObject<T> {
    Vector(Vector),
    Object(T),
}

pub(in crate::animation) type Key = VectorOrObject<Box<KeyFields>>;
pub(in crate::animation) type ChannelDef = VectorOrObject<ChannelObject>;

impl<'de, T: Deserialize<'de>> Deserialize<'de> for VectorOrObject<T> {
    /// Dispatches by JSON shape once, so large keyframe maps do not get buffered and retried.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        deserializer.deserialize_any(VectorVisitor(PhantomData))
    }
}

struct VectorVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for VectorVisitor<T> {
    type Value = VectorOrObject<T>;

    /// Describes the input accepted by a Bedrock channel.
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a numeric or Molang vector, or a keyframe object")
    }

    /// Reads a numeric scalar without an intermediate syntax tree.
    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
        Ok(VectorOrObject::Vector(Vector::Uniform(Axis::Number(
            value as f32,
        ))))
    }
    /// Integer axes use the same precision as interpolated keyframes.
    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(VectorOrObject::Vector(Vector::Uniform(Axis::Number(
            value as f32,
        ))))
    }
    /// Positive integer axes use the same precision as interpolated keyframes.
    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(VectorOrObject::Vector(Vector::Uniform(Axis::Number(
            value as f32,
        ))))
    }
    /// A string scalar is Molang source, resolved relative to its bone.
    fn visit_str<E: serde::de::Error>(
        self,
        source: &str,
    ) -> Result<Self::Value, E> {
        self.visit_string(source.to_owned())
    }
    /// Reuse owned strings supplied by the deserializer.
    fn visit_string<E>(self, source: String) -> Result<Self::Value, E> {
        Ok(VectorOrObject::Vector(Vector::Uniform(Axis::Expression(
            source,
        ))))
    }
    /// An explicit null key has zero axes.
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(VectorOrObject::Vector(Vector::default()))
    }
    /// Unsupported boolean vectors follow the same fallback as null.
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(VectorOrObject::Vector(Vector::default()))
    }

    /// Reads at most three axes; a one-element array broadcasts its expression just once.
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> Result<Self::Value, A::Error> {
        let Some(x) = seq.next_element()? else {
            return Ok(VectorOrObject::Vector(Vector::default()));
        };
        let Some(y) = seq.next_element()? else {
            return Ok(VectorOrObject::Vector(Vector::Uniform(x)));
        };
        let z = seq.next_element()?.unwrap_or_default();
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(VectorOrObject::Vector(Vector::Axes([x, y, z])))
    }

    /// Decodes an object using the schema for the current keyframe position.
    fn visit_map<A: MapAccess<'de>>(
        self,
        map: A,
    ) -> Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
            .map(VectorOrObject::Object)
    }
}

impl<'de> Deserialize<'de> for Vector {
    /// Keeps an explicit null or malformed pre/post side as a zero vector.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Ok(
            match VectorOrObject::<IgnoredAny>::deserialize(deserializer)? {
                VectorOrObject::Vector(value) => value,
                VectorOrObject::Object(_) => Self::default(),
            },
        )
    }
}

/// Sides of a detailed key; each can fall back to the shared vector or the other side.
#[derive(TypedBuilder)]
#[builder(field_defaults(default))]
pub(in crate::animation) struct KeyFields {
    #[builder(default)]
    pub pre: Option<Vector>,
    #[builder(default)]
    pub post: Option<Vector>,
    #[builder(default)]
    pub vector: Option<Vector>,
    pub lerp_mode: Interpolation,
}

#[derive(Default, PartialEq, Eq)]
pub(in crate::animation) enum Interpolation {
    CatmullRom,
    #[default]
    Linear,
}

impl From<ModeValue<'_>> for Interpolation {
    /// Only the literal string `catmullrom` opts a key into spline interpolation.
    fn from(mode: ModeValue<'_>) -> Self {
        match mode {
            ModeValue::Name(name) if name == "catmullrom" => Self::CatmullRom,
            _ => Self::Linear,
        }
    }
}

/// The presence of any finite timestamp makes this a timed channel, even alongside single-key fields.
pub(in crate::animation) enum ChannelObject {
    Single(Box<KeyFields>),
    Timed(TimeMap<Key>),
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum FrameField {
    Pre,
    Post,
    Vector,
    LerpMode,
    Other(String),
}

/// Both a channel and a timed key accept pre/post fields. Only the outer object accepts times.
struct FrameVisitor {
    accept_times: bool,
}

impl<'de> Visitor<'de> for FrameVisitor {
    type Value = (KeyFields, TimeMap<Key>);

    /// Describes both accepted object shapes.
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Bedrock keyframe or a map of timestamped keys")
    }

    /// Reads fixed fields and numeric keys in one pass, skipping unrelated extension data.
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> Result<Self::Value, A::Error> {
        let mut fields = KeyFields::default();
        let mut keys = TimeMap::default();
        while let Some(field) = map.next_key()? {
            match field {
                FrameField::Pre => fields.pre = Some(map.next_value()?),
                FrameField::Post => fields.post = Some(map.next_value()?),
                FrameField::Vector => fields.vector = Some(map.next_value()?),
                FrameField::LerpMode => {
                    fields.lerp_mode = map.next_value::<ModeValue<'_>>()?.into()
                },
                FrameField::Other(name) if self.accept_times => {
                    keys.read_member(name, &mut map)?
                },
                FrameField::Other(_) => {
                    map.next_value::<IgnoredAny>()?;
                },
            }
        }
        Ok((fields, keys))
    }
}

impl<'de> Deserialize<'de> for KeyFields {
    /// A detailed key has no further level of timed keys.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        deserializer
            .deserialize_map(FrameVisitor {
                accept_times: false,
            })
            .map(|(fields, _)| fields)
    }
}

impl<'de> Deserialize<'de> for ChannelObject {
    /// Classifies the channel after all keys have been read, independent of property order.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let (fields, keys) = deserializer
            .deserialize_map(FrameVisitor { accept_times: true })?;
        Ok(if keys.entries.is_empty() {
            Self::Single(Box::new(fields))
        } else {
            Self::Timed(keys)
        })
    }
}

impl Default for KeyFields {
    /// Uses the format defaults for fields that are absent from the authored object.
    fn default() -> Self {
        Self::builder().build()
    }
}
