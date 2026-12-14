//! Species-specific growth rules. Shape and material use the same root decision.
use super::super::{profile::Crown, surface::Surface};
use crate::Biome;
use glam::Vec2;
use typed_builder::TypedBuilder;

// Keep the array order, discriminants and content keys in one declaration.
// Registry IDs remain independent of the order of entries in the pack.
macro_rules! species {
    ($($variant:ident => $key:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub(in super::super) enum Species { $($variant),+ }

        impl Species {
            pub(in super::super) const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Return the pack key for this exact growth habit.
            pub(in super::super) const fn name(self) -> &'static str {
                match self { $(Self::$variant => $key),+ }
            }
        }
    };
}

species! {
    Oak => "oak",
    Chestnut => "chestnut",
    Birch => "birch",
    Maple => "maple",
    Pine => "pine",
    Fir => "fir",
    Larch => "larch",
    Redwood => "redwood",
    Acacia => "acacia",
    Baobab => "baobab",
    Kapok => "kapok",
    Willow => "willow",
    Cedar => "cedar",
    Cherry => "cherry",
    Frostpine => "frostpine",
    Palm => "palm",
    Mangrove => "mangrove",
}

/// Dimensions are in blocks at maturity, with the first lateral measured along the trunk.
#[derive(TypedBuilder)]
pub(super) struct Habit {
    pub height: f32,
    pub radius: f32,
    pub lean: f32,
    pub first: f32,
    pub laterals: u32,
    pub reach: f32,
    pub leaves: Vec2,
    #[builder(default = 3)]
    pub depth: u32,
}

impl Habit {
    // Includes the maximum leader spread factor for all conifers.
    pub(super) const WIDEST_LEAVES: f32 = 5.;
}

impl Species {
    /// Blend the local grove preference with individual variation. Sparse open
    /// woodland, wet riverbanks and dense forests should have distinct mixtures.
    pub(super) fn select(surface: Surface, roll: f32, grove: f32) -> Self {
        let pick = (roll + grove * 0.38).clamp(0., 1.);
        match surface.profile.crown {
            Crown::Jungle if roll < 0.13 => Self::Chestnut,
            Crown::Jungle => Self::Kapok,
            Crown::Flat if roll < 0.14 => Self::Baobab,
            Crown::Flat => Self::Acacia,
            Crown::Palm => Self::Palm,
            Crown::Willow if surface.temperature > 0.15 && pick < 0.74 => {
                Self::Mangrove
            },
            Crown::Willow => Self::Willow,
            Crown::Round | Crown::Mixed
                if (-0.16..0.27).contains(&surface.temperature)
                    && (0.37..0.85).contains(&surface.moisture)
                    && (roll < 0.025 || (grove > 0.36 && pick < 0.77)) =>
            {
                Self::Cherry
            },
            Crown::Mixed
                if surface.biome == Biome::RiverValley && pick < 0.44 =>
            {
                Self::Willow
            },
            Crown::Mixed if pick < 0.24 => Self::Fir,
            Crown::Mixed if pick < 0.44 => Self::Pine,
            Crown::Conifer if surface.biome == Biome::Taiga && roll < 0.035 => {
                Self::Redwood
            },
            Crown::Conifer
                if surface.biome == Biome::Snowy
                    && (roll < 0.64 || surface.temperature < -0.64) =>
            {
                Self::Frostpine
            },
            Crown::Conifer
                if (0.36..0.53).contains(&pick) && surface.moisture > 0.36 =>
            {
                Self::Cedar
            },
            Crown::Conifer if pick < 0.39 => Self::Fir,
            Crown::Conifer if pick > 0.93 => Self::Larch,
            Crown::Conifer => Self::Pine,
            _ if pick > 0.93 => Self::Maple,
            _ if pick > 0.73 => Self::Birch,
            _ if pick > 0.48 => Self::Chestnut,
            _ => Self::Oak,
        }
    }

    /// Unlike a height map of leaves, these parameters control where the next
    /// generation of tapered limbs can bud and how much light it can capture.
    pub(super) fn habit(self) -> Habit {
        let base = Habit::builder();
        match self {
            Self::Oak => base
                .height(11.)
                .radius(1.8)
                .lean(0.23)
                .first(0.41)
                .laterals(6)
                .reach(7.2)
                .leaves(Vec2::new(2.7, 2.3))
                .build(),
            Self::Chestnut => base
                .height(13.)
                .radius(1.85)
                .lean(0.16)
                .first(0.36)
                .laterals(7)
                .reach(7.5)
                .leaves(Vec2::new(3.1, 2.6))
                .build(),
            Self::Birch => base
                .height(21.)
                .radius(1.1)
                .lean(0.10)
                .first(0.44)
                .laterals(9)
                .reach(4.)
                .depth(2)
                .leaves(Vec2::new(2.4, 3.1))
                .build(),
            Self::Maple => base
                .height(12.)
                .radius(1.45)
                .lean(0.19)
                .first(0.4)
                .laterals(6)
                .reach(6.3)
                .leaves(Vec2::new(2.7, 2.8))
                .build(),
            Self::Pine => base
                .height(29.)
                .radius(1.48)
                .lean(0.06)
                .first(0.29)
                .laterals(25)
                .reach(6.4)
                .depth(2)
                .leaves(Vec2::new(1.95, 1.65))
                .build(),
            Self::Fir => base
                .height(34.)
                .radius(2.15)
                .lean(0.035)
                .first(0.18)
                .laterals(34)
                .reach(7.2)
                .depth(2)
                .leaves(Vec2::new(2.3, 1.75))
                .build(),
            Self::Larch => base
                .height(23.)
                .radius(1.35)
                .lean(0.07)
                .first(0.25)
                .laterals(21)
                .reach(5.4)
                .depth(2)
                .leaves(Vec2::new(1.95, 1.55))
                .build(),
            Self::Redwood => base
                .height(68.)
                .radius(3.15)
                .lean(0.025)
                .first(0.41)
                .laterals(44)
                .reach(9.)
                .depth(2)
                .leaves(Vec2::new(2.75, 2.3))
                .build(),
            Self::Acacia => base
                .height(8.)
                .radius(1.35)
                .lean(0.41)
                .first(0.58)
                .laterals(5)
                .reach(6.)
                .leaves(Vec2::new(3.1, 1.3))
                .build(),
            Self::Baobab => base
                .height(21.)
                .radius(5.6)
                .lean(0.1)
                .first(0.74)
                .laterals(8)
                .reach(9.5)
                .leaves(Vec2::new(3.8, 2.3))
                .build(),
            Self::Kapok => base
                .height(37.)
                .radius(2.7)
                .lean(0.09)
                .first(0.64)
                .laterals(7)
                .reach(11.5)
                .leaves(Vec2::new(Habit::WIDEST_LEAVES, 2.5))
                .build(),
            Self::Cedar => base
                .height(24.)
                .radius(1.95)
                .lean(0.10)
                .first(0.26)
                .laterals(19)
                .reach(7.8)
                .depth(2)
                .leaves(Vec2::new(3.2, 1.5))
                .build(),
            Self::Cherry => base
                .height(8.)
                .radius(1.28)
                .lean(0.26)
                .first(0.38)
                .laterals(5)
                .reach(5.)
                .leaves(Vec2::new(2.8, 1.86))
                .build(),
            Self::Frostpine => base
                .height(19.)
                .radius(1.36)
                .lean(0.07)
                .first(0.17)
                .laterals(22)
                .reach(5.3)
                .depth(2)
                .leaves(Vec2::new(2.25, 2.15))
                .build(),
            Self::Palm => base
                .height(14.)
                .radius(1.08)
                .lean(0.34)
                .first(0.96)
                .laterals(10)
                .reach(7.2)
                .depth(2)
                .leaves(Vec2::new(1.36, 1.14))
                .build(),
            Self::Mangrove => base
                .height(12.)
                .radius(1.38)
                .lean(0.21)
                .first(0.57)
                .laterals(6)
                .reach(5.3)
                .leaves(Vec2::new(2.8, 2.2))
                .build(),
            Self::Willow => base
                .height(11.)
                .radius(1.8)
                .lean(0.25)
                .first(0.47)
                .laterals(7)
                .reach(6.6)
                .leaves(Vec2::new(2.4, 2.65))
                .build(),
        }
    }

    /// Vertical growth per unit of horizontal extension at this fork.
    pub(super) fn rise(self, level: u32, terminal: bool, random: f32) -> f32 {
        match self {
            Species::Cedar if !terminal => -0.09 + 0.23 * random,
            Species::Cherry if level == 1 => 0.36 + 0.57 * random,
            Species::Cherry => 0.06 + 0.25 * random,
            Species::Mangrove => 0.04 + 0.47 * random,
            Species::Willow if terminal => -1.6 - 2.9 * random,
            Species::Willow if level == 2 => -0.55 + 0.72 * random,
            Species::Acacia => {
                if terminal {
                    0.04
                } else {
                    0.16 + 0.24 * random
                }
            },
            Species::Baobab if level == 1 => 0.6 + 0.65 * random,
            Species::Kapok => 0.19 + 0.51 * random,
            Species::Birch => 0.55 + 0.9 * random,
            _ if self.has_leader() => {
                if terminal {
                    0.18 + 0.33 * random
                } else {
                    -0.28 + 0.44 * random
                }
            },
            _ => 0.24 + 0.76 * random,
        }
    }

    /// Conifers keep a single dominant leader and shorten lateral boughs near its tip.
    pub(in super::super) fn has_leader(self) -> bool {
        matches!(
            self,
            Self::Pine
                | Self::Fir
                | Self::Larch
                | Self::Redwood
                | Self::Cedar
                | Self::Frostpine
        )
    }
}
