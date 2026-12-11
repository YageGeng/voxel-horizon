//! Namespaced content ids (`namespace:path`).

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// A content id: `namespace:path`, e.g. `horizon:block/stone`.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(try_from = "String")]
pub struct ResourceLocation {
    /// Owner of the content, e.g. `horizon`.
    namespace: String,
    /// Path inside the namespace, e.g. `block/stone`.
    path: String,
}

/// An id that is not `namespace:path` with valid characters.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("invalid id `{text}`: {reason}")]
pub struct LocationError {
    /// The rejected text.
    pub text: String,
    /// What is wrong with it.
    pub reason: &'static str,
}

impl ResourceLocation {
    /// An empty sentinel for fallback statics. It cannot be parsed as a content id.
    pub const EMPTY: Self = Self {
        namespace: String::new(),
        path: String::new(),
    };

    /// Namespace of ids written without one. Deliberately not MC's
    /// `minecraft`: bare ids refer to this engine's built-in content.
    pub const DEFAULT_NAMESPACE: &str = "horizon";

    /// Builds an id from its parts, validating both.
    ///
    /// # Errors
    /// [`LocationError`] for empty parts or characters outside MC's sets.
    pub fn new(namespace: &str, path: &str) -> Result<Self, LocationError> {
        let text = format!("{namespace}:{path}");
        let error = |reason| LocationError {
            text: text.clone(),
            reason,
        };
        if namespace.is_empty() || path.is_empty() {
            return Err(error("namespace and path must not be empty"));
        }
        if !namespace.chars().all(ResourceLocation::namespace_char) {
            return Err(error("namespace allows only a-z 0-9 _ . -"));
        }
        if !path
            .chars()
            .all(|c| c == '/' || ResourceLocation::namespace_char(c))
        {
            return Err(error("path allows only a-z 0-9 _ . - /"));
        }
        Ok(Self {
            namespace: namespace.to_owned(),
            path: path.to_owned(),
        })
    }

    /// The namespace, e.g. `horizon`.
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// The path, e.g. `block/stone`.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Characters MC allows in a namespace.
    fn namespace_char(c: char) -> bool {
        matches!(c, 'a'..='z' | '0'..='9' | '_' | '.' | '-')
    }
}

impl FromStr for ResourceLocation {
    type Err = LocationError;

    /// Parses `namespace:path`, or `path` in the default namespace.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (namespace, path) = match text.split_once(':') {
            Some((namespace, path)) => (namespace, path),
            None => (ResourceLocation::DEFAULT_NAMESPACE, text),
        };
        if path.contains(':') {
            return Err(LocationError {
                text: text.to_owned(),
                reason: "more than one `:`",
            });
        }
        // Report the text as written, not the expanded form.
        ResourceLocation::new(namespace, path).map_err(|e| LocationError {
            text: text.to_owned(),
            reason: e.reason,
        })
    }
}

impl TryFrom<String> for ResourceLocation {
    type Error = LocationError;

    /// Parses an owned id, as serde hands it over; see [`FromStr`].
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for ResourceLocation {
    /// Writes `namespace:path`, always with the namespace.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.namespace, self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An unqualified id gets the default namespace.
    #[test]
    fn bare_path_defaults_to_horizon() {
        assert_eq!(
            "stone".parse::<ResourceLocation>().unwrap(),
            "horizon:stone".parse().unwrap()
        );
    }

    /// Display always writes the namespace and round-trips.
    #[test]
    fn display_round_trips() {
        let id: ResourceLocation = "block/cube_all".parse().unwrap();
        assert_eq!(id.to_string(), "horizon:block/cube_all");
        assert_eq!(id.to_string().parse::<ResourceLocation>().unwrap(), id);
    }

    /// Upper case, empty parts and extra colons are rejected with the text.
    #[test]
    fn invalid_ids_name_the_text() {
        for bad in [
            "Horizon:Stone",
            ":stone",
            "horizon:",
            "a:b:c",
            "horizon:st one",
        ] {
            let err = bad.parse::<ResourceLocation>().unwrap_err();
            assert_eq!(err.text, bad);
        }
    }

    /// Serde string values pass through the same location parser.
    #[test]
    fn deserializes_from_string() {
        use serde::de::value::{Error, StrDeserializer};

        let id = ResourceLocation::deserialize(StrDeserializer::<Error>::new(
            "horizon:log",
        ))
        .unwrap();
        assert_eq!(id.path(), "log");
        assert_eq!(id.namespace(), "horizon");
    }
}
