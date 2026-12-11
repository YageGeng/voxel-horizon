//! JSON shapes shared by Bedrock animation and controller files.

use std::fmt;
use std::marker::PhantomData;

use indexmap::IndexMap;
use serde::de::{
    IgnoredAny, MapAccess, SeqAccess, Visitor,
    value::{MapAccessDeserializer, SeqAccessDeserializer},
};
use serde::{Deserialize, Deserializer};

use crate::molang::Program;

/// Implements only the wire decoder for a normal Rust struct. The exhaustive destructure
/// keeps the field list in sync. Field names support Serde attributes such as `rename`.
/// Known members overwrite earlier occurrences; unknown members are skipped in place.
macro_rules! deserialize_record {
    ($record:ident, $map:ident { $($(#[$attr:meta])* $field:ident: $read:expr),* $(,)? }) => {
        impl<'de> serde::Deserialize<'de> for $record {
            /// Applies the object's fields in their authored order.
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[allow(non_camel_case_types)]
                #[derive(serde::Deserialize)]
                #[serde(field_identifier)]
                enum Field { $($(#[$attr])* $field,)* #[serde(other)] Unknown }

                struct RecordVisitor;
                impl<'de> serde::de::Visitor<'de> for RecordVisitor {
                    type Value = $record;

                    /// Names the expected record in deserialization errors.
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(concat!("a ", stringify!($record), " object"))
                    }

                    /// Each decoder consumes exactly one value before reading the next key.
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut $map: A) -> Result<$record, A::Error> {
                        let mut record = $record::default();
                        let $record { $($field,)* } = &mut record;
                        while let Some(key) = $map.next_key()? {
                            match key {
                                $(Field::$field => *$field = $read,)*
                                Field::Unknown => { $map.next_value::<serde::de::IgnoredAny>()?; }
                            }
                        }
                        Ok(record)
                    }
                }
                deserializer.deserialize_map(RecordVisitor)
            }
        }
    };
}

pub(crate) use deserialize_record;

/// A record or named map, defaulted when the input is not an object.
#[derive(Default)]
pub(crate) struct Object<T>(pub T);

/// A required object field whose absence must remain distinguishable from an empty object.
pub(crate) struct OptionalObject<T>(pub Option<T>);

/// A controller list; a non-array contributes no entries.
pub(crate) struct Array<T>(pub Vec<T>);

#[derive(Clone, Copy)]
enum Shape {
    Object,
    Array,
}

/// Dispatches by container shape before reading its contents. Accepted collections stream
/// into Serde; unsupported collections are consumed without building a temporary tree.
struct ContainerVisitor<T> {
    shape: Shape,
    output: PhantomData<T>,
}

impl Shape {
    /// Reads a container directly or returns `None` after skipping a different shape.
    fn read<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Option<T>, D::Error> {
        deserializer.deserialize_any(ContainerVisitor {
            shape: self,
            output: PhantomData,
        })
    }
}

impl<'de, T: Deserialize<'de> + Default> Deserialize<'de> for Object<T> {
    /// A malformed named animation, bone or state has the defaults of an empty object.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Ok(Self(Shape::Object.read(deserializer)?.unwrap_or_default()))
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for OptionalObject<T> {
    /// Retains whether the authored value was an object.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Shape::Object.read(deserializer).map(Self)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Array<T> {
    /// Each element decides its own fallback without buffering its siblings.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Ok(Self(Shape::Array.read(deserializer)?.unwrap_or_default()))
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for ContainerVisitor<T> {
    type Value = Option<T>;

    /// Describes the accepted Bedrock container.
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.shape {
            Shape::Object => "a JSON object",
            Shape::Array => "a JSON array",
        })
    }

    /// Pass object entries directly to the selected decoder.
    fn visit_map<A: MapAccess<'de>>(
        self,
        map: A,
    ) -> Result<Self::Value, A::Error> {
        let input = MapAccessDeserializer::new(map);
        match self.shape {
            Shape::Object => T::deserialize(input).map(Some),
            Shape::Array => IgnoredAny::deserialize(input).map(|_| None),
        }
    }

    /// Pass array items directly to the selected decoder.
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        seq: A,
    ) -> Result<Self::Value, A::Error> {
        let input = SeqAccessDeserializer::new(seq);
        match self.shape {
            Shape::Array => T::deserialize(input).map(Some),
            Shape::Object => IgnoredAny::deserialize(input).map(|_| None),
        }
    }

    /// Null has no members.
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    /// Boolean values have no members.
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    /// Signed integers have no members.
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }
    /// Unsigned integers have no members.
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }
    /// Fractional numbers have no members.
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    /// Strings have no members.
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
}

/// Numeric keys retain their spelling for last-member-wins and stable ordering at equal
/// times. Non-finite timestamps are skipped before their values reach a model's compiler.
pub(crate) struct TimeMap<T> {
    pub entries: IndexMap<String, (f32, T)>,
}

impl<T> Default for TimeMap<T> {
    /// Creates an empty time map without allocating.
    fn default() -> Self {
        Self {
            entries: IndexMap::new(),
        }
    }
}

impl<T> TimeMap<T> {
    /// Reads a possible timestamp in either a timed map or a mixed Bedrock channel object.
    pub fn read_member<'de, A: MapAccess<'de>>(
        &mut self,
        key: String,
        map: &mut A,
    ) -> Result<(), A::Error>
    where
        T: Deserialize<'de>,
    {
        if let Some(time) = key.parse::<f32>().ok().filter(|t| t.is_finite()) {
            self.entries.insert(key, (time, map.next_value()?));
        } else {
            map.next_value::<IgnoredAny>()?;
        }
        Ok(())
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for TimeMap<T> {
    type Value = Self;

    /// Describes an authored map of timeline or curve keys.
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map of timestamped values")
    }

    /// Filters invalid entries without disturbing valid siblings.
    fn visit_map<A: MapAccess<'de>>(
        mut self,
        mut map: A,
    ) -> Result<Self, A::Error> {
        while let Some(key) = map.next_key()? {
            self.read_member(key, &mut map)?;
        }
        Ok(self)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for TimeMap<T> {
    /// Decodes only the finite timestamp entries of an object.
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        deserializer.deserialize_map(Self::default())
    }
}

/// A field or collection entry whose unsupported shapes can be ignored independently.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Entry<T> {
    Known(T),
    Invalid(IgnoredAny),
}

impl<T> Entry<T> {
    /// Borrows a supported entry while walking a list of mixed authored values.
    pub fn as_option(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            Self::Invalid(_) => None,
        }
    }

    /// Extracts a supported value after consuming the complete JSON entry.
    pub fn into_option(self) -> Option<T> {
        match self {
            Self::Known(value) => Some(value),
            Self::Invalid(_) => None,
        }
    }
}

/// Either spelling of a Bedrock field that accepts one item or a list of items.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum OneOrMany<T> {
    Many(Vec<T>),
    One(T),
}

impl<T> Default for OneOrMany<T> {
    /// An omitted list contributes no items.
    fn default() -> Self {
        Self::Many(Vec::new())
    }
}

impl<T> AsRef<[T]> for OneOrMany<T> {
    /// Exposes both spellings in authored order without allocating a singleton list.
    fn as_ref(&self) -> &[T] {
        match self {
            Self::Many(items) => items,
            Self::One(item) => std::slice::from_ref(item),
        }
    }
}

/// A Bedrock effect object. Additional audio metadata is optional.
#[derive(Default)]
pub(crate) struct Effect {
    /// Literal clip name in the model's sound directory.
    name: String,
}

deserialize_record!(
    Effect,
    map {
        #[serde(rename = "effect")]
        name: map
            .next_value::<Entry<_>>()?
            .into_option()
            .unwrap_or_default(),
    }
);

pub(crate) type Effects = OneOrMany<Object<Effect>>;

impl Effects {
    /// Builds playback statements only for entries with a nonempty authored name.
    pub fn programs(&self) -> impl Iterator<Item = Program> {
        self.as_ref()
            .iter()
            .map(|item| item.0.name.as_str())
            .filter(|name| !name.is_empty())
            .map(Program::play_effect)
    }
}
