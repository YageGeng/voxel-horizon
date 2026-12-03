//! Content-authored resistance to bare-hand mining.

use std::time::Duration;

use serde::Deserialize;

/// A finite, nonnegative hardness shared by every state of a block kind.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(try_from = "f64")]
pub struct Hardness(f64);

impl Hardness {
    /// Blocks with zero hardness break on contact.
    pub const ZERO: Self = Self(0.0);

    /// Returns the uninterrupted game time needed to mine this block by hand.
    #[must_use]
    pub fn bare_hand_seconds(self) -> f64 {
        self.0 * 1.5
    }

    /// Rounds the deadline once to the game clock's resolution; only zero hardness is instant.
    #[must_use]
    pub fn bare_hand_duration(self) -> Duration {
        if self.0 == 0.0 {
            return Duration::ZERO;
        }
        Duration::try_from_secs_f64(self.bare_hand_seconds())
            .unwrap_or(Duration::MAX)
            .max(Duration::from_nanos(1))
    }
}

impl Default for Hardness {
    /// Keeps content packs without an explicit hardness playable.
    fn default() -> Self {
        Self(1.0)
    }
}

impl TryFrom<f32> for Hardness {
    type Error = &'static str;

    /// Preserves the public conversion for callers supplying single-precision values.
    fn try_from(value: f32) -> Result<Self, Self::Error> {
        Self::try_from(f64::from(value))
    }
}

impl TryFrom<f64> for Hardness {
    type Error = &'static str;

    /// Rejects values that would make the mining timer run backwards or never finish.
    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if value >= 0.0 && (value * 1.5).is_finite() {
            Ok(Self(value))
        } else {
            Err(
                "block hardness and its mining time must be finite and nonnegative",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zero breaks immediately and harder blocks take strictly longer across the supported range.
    #[test]
    fn hardness_scales_duration_and_rejects_invalid_values() {
        let values = [0.0, 0.25, 1.0, 3.0, f32::MAX].map(|value| {
            Hardness::try_from(value).unwrap().bare_hand_seconds()
        });
        assert!(values[0].abs() < f64::EPSILON);
        assert!((values[2] - 1.5).abs() < f64::EPSILON);
        assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(values[4].is_finite());
        for invalid in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(
                Hardness::try_from(invalid)
                    .unwrap_err()
                    .contains("hardness")
            );
        }
    }
}
