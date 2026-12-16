//! Stable wildlife identities and physical dimensions shared by both endpoints.

use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Keep the postcard variants append-only and the textual save names independent of locale.
#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum AnimalKind {
    Sailbuck,
    Hazelcurl,
    Reedheron,
}

impl AnimalKind {
    pub const ALL: [Self; 3] =
        [Self::Sailbuck, Self::Hazelcurl, Self::Reedheron];

    /// Return the pack, localization and on-disk basename for this species.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sailbuck => "sailbuck",
            Self::Hazelcurl => "hazelcurl",
            Self::Reedheron => "reedheron",
        }
    }

    /// Measure the solid torso from its feet, excluding decorative tips and tails.
    pub const fn size(self) -> Vec3 {
        match self {
            Self::Sailbuck => Vec3::new(0.64, 1.26, 0.64),
            Self::Hazelcurl => Vec3::new(0.40, 0.50, 0.40),
            Self::Reedheron => Vec3::new(0.30, 0.94, 0.30),
        }
    }
}

/// Public actions have no embedded AI targets or player identities.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum AnimalAction {
    #[default]
    Idle,
    Walk,
    Forage,
    Flee,
    Follow,
    Eat,
    Wade,
    Recover,
}

impl AnimalAction {
    /// The non-looping meal is shared by authoritative timing and delayed playback.
    pub const EAT_TICKS: u64 = 30;
    /// Remaining ticks use the same width in live state, saved records and spawn baselines.
    pub const FEED_COOLDOWN: u16 = 150;

    /// Use the same short clip names as the bundled numeric animation tracks.
    pub const fn clip(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::Forage => "forage",
            Self::Flee => "flee",
            Self::Follow => "follow",
            Self::Eat => "eat",
            Self::Wade => "wade",
            Self::Recover => "recover",
        }
    }
}
