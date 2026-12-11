//! Stable player identifiers for world saves.

use serde::{Deserialize, Serialize};

/// A player identifier that can be used as a file name within the world's player directory.
#[derive(
    Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct PlayerId(String);

/// Why a player identifier could not be accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PlayerIdError {
    /// The identifier has no characters.
    #[error("player ID must not be empty")]
    Empty,
    /// The identifier is longer than the file format allows.
    #[error("player ID must be at most 64 bytes")]
    TooLong,
    /// The identifier contains a character outside the file name alphabet.
    #[error(
        "player ID allows only ASCII letters, digits, hyphens and underscores"
    )]
    InvalidCharacter,
}

impl PlayerId {
    /// Validates and stores a stable player identifier.
    ///
    /// # Errors
    /// Returns a [`PlayerIdError`] for an empty identifier, more than 64 bytes, or a
    /// character other than an ASCII letter, digit, hyphen or underscore.
    pub fn new(raw: impl Into<String>) -> Result<Self, PlayerIdError> {
        Self::try_from(raw.into())
    }

    /// The default identity of the single-player client.
    #[must_use]
    pub fn local() -> Self {
        Self("local".to_owned())
    }

    /// The identifier as stored in the save path.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PlayerId {
    type Error = PlayerIdError;

    /// Checks the file name rules for both construction and deserialization.
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        if raw.is_empty() {
            return Err(PlayerIdError::Empty);
        }
        if raw.len() > 64 {
            return Err(PlayerIdError::TooLong);
        }
        if !raw.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
        }) {
            return Err(PlayerIdError::InvalidCharacter);
        }
        Ok(Self(raw))
    }
}

impl From<PlayerId> for String {
    /// Takes the identifier string for serialization.
    fn from(id: PlayerId) -> Self {
        id.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Accepts the supported alphabet and both ends of the length range.
    #[test]
    fn valid_ids() {
        assert_eq!(PlayerId::local().as_str(), "local");
        for raw in ["A", "alice-2_B", &"z".repeat(64)] {
            assert_eq!(PlayerId::new(raw).unwrap().as_str(), raw);
        }
    }

    /// Rejects empty identifiers.
    #[test]
    fn empty_id() {
        assert_eq!(PlayerId::new(""), Err(PlayerIdError::Empty));
    }

    /// Rejects identifiers beyond the length limit.
    #[test]
    fn oversized_id() {
        assert_eq!(PlayerId::new("x".repeat(65)), Err(PlayerIdError::TooLong));
    }

    /// Rejects path traversal, path separators and non-ASCII characters.
    #[test]
    fn unsafe_ids() {
        for raw in ["../foo", "a/b", r"a\b", ".", "é"] {
            assert_eq!(
                PlayerId::new(raw),
                Err(PlayerIdError::InvalidCharacter)
            );
        }
    }
}
