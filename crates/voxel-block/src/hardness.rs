//! Content-authored resistance to mining.

use std::time::Duration;

use serde::Deserialize;

/// A finite, nonnegative hardness shared by every state of a block kind.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(try_from = "f64")]
pub struct Hardness(f64);

impl Hardness {
    /// Blocks with zero hardness break on contact.
    pub const ZERO: Self = Self(0.0);

    /// Seconds per unit of hardness for a bare hand on a block that drops, matching vanilla
    /// Edition's progress of speed / hardness / 30 per tick.
    const HARVEST_SECONDS: f64 = 1.5;
    /// Seconds per unit of hardness when the block will not drop: 100 ticks instead of 30.
    const NO_HARVEST_SECONDS: f64 = 5.0;

    /// Returns the uninterrupted game time needed to mine this block `speed` times faster
    /// than a bare hand, longer when it will not drop. Rounds once to the game clock's
    /// resolution; only zero hardness is instant.
    #[must_use]
    pub fn duration(self, speed: f64, harvests: bool) -> Duration {
        if self.0 == 0.0 {
            return Duration::ZERO;
        }
        let per = if harvests {
            Self::HARVEST_SECONDS
        } else {
            Self::NO_HARVEST_SECONDS
        };
        Duration::try_from_secs_f64(self.0 * per / speed)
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
        if value >= 0.0 && (value * Self::NO_HARVEST_SECONDS).is_finite() {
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

    /// Zero breaks immediately and harder blocks take strictly longer across the supported
    /// range; a block that will not drop takes 10/3 as long and a faster tool proportionally
    /// less.
    #[test]
    fn hardness_scales_duration_and_rejects_invalid_values() {
        let seconds = |value: f32, speed: f64, harvests: bool| {
            Hardness::try_from(value)
                .unwrap()
                .duration(speed, harvests)
                .as_secs_f64()
        };
        let values = [0.0, 0.25, 1.0, 3.0, f32::MAX]
            .map(|value| seconds(value, 1.0, true));
        assert!(values[0].abs() < f64::EPSILON);
        assert!((values[2] - 1.5).abs() < f64::EPSILON);
        assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
        assert!((seconds(1.5, 1.0, false) - 7.5).abs() < f64::EPSILON);
        assert!((seconds(1.5, 4.0, true) - 0.5625).abs() < f64::EPSILON);
        assert!(seconds(0.0, 1.0, false).abs() < f64::EPSILON);
        for invalid in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(
                Hardness::try_from(invalid)
                    .unwrap_err()
                    .contains("hardness")
            );
        }
    }
}
