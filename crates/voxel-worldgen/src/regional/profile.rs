//! One profile per biome. Climate chooses a profile; physical passes consume its roles.
use crate::Biome;
use std::sync::LazyLock;
use typed_builder::TypedBuilder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Crown {
    Round,
    Mixed,
    Conifer,
    Flat,
    Jungle,
    Willow,
}

/// The primary substrate before local slope and water overrides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ground {
    Grass,
    Rock,
    Ice,
    RedRock,
    Sand,
    Snow,
    Mud,
    Bank,
    Seabed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cover {
    Meadow,
    Sand,
    Snow,
    Cliff,
    Ice,
    RedRock,
    Mud,
}

/// Each habitat selects one mutually exclusive decoration distribution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scatter {
    Ordinary,
    Bare,
    Desert,
    Badlands,
    Scree,
    Beach,
    Wet,
    Dry,
    Flowers,
    Jungle,
    Boreal,
    Reeds,
    Aquatic,
    Reef,
}

/// Store these immutable rules once, not in every cached horizontal cell.
#[derive(Debug, PartialEq, TypedBuilder)]
pub(super) struct BiomeProfile {
    pub trees: f32,
    pub crown: Crown,
    pub soil: i32,
    #[builder(default=Ground::Grass)]
    pub ground: Ground,
    #[builder(default=Scatter::Ordinary)]
    pub scatter: Scatter,
    #[builder(default = 1.)]
    pub richness: f32,
}

impl BiomeProfile {
    /// Materialize each profile once in stable wire order for constant-time lookup.
    pub(super) fn get(biome: Biome) -> &'static Self {
        static PROFILES: LazyLock<[BiomeProfile; Biome::ALL.len()]> =
            LazyLock::new(|| Biome::ALL.map(BiomeProfile::from));
        PROFILES.get(biome as usize).expect("valid biome index")
    }
}

impl From<Biome> for BiomeProfile {
    /// Configure ecological roles together so adding a habitat requires one exhaustive entry.
    fn from(biome: Biome) -> Self {
        use Biome::*;
        let base = Self::builder();
        match biome {
            // Keep building clearings open while retaining occasional timber.
            Plains => base.trees(0.016).crown(Crown::Round).soil(0).build(),
            Meadow => base
                .trees(0.065)
                .crown(Crown::Round)
                .soil(1)
                .scatter(Scatter::Flowers)
                .build(),
            Forest => base.trees(0.69).crown(Crown::Round).soil(1).build(),
            MixedForest => base.trees(0.46).crown(Crown::Mixed).soil(1).build(),
            Taiga => base
                .trees(0.55)
                .crown(Crown::Conifer)
                .soil(0)
                .scatter(Scatter::Boreal)
                .build(),
            Tundra => base
                .trees(0.034)
                .crown(Crown::Conifer)
                .soil(-2)
                .scatter(Scatter::Boreal)
                .build(),
            Snowy => base
                .trees(0.16)
                .crown(Crown::Conifer)
                .soil(-1)
                .ground(Ground::Snow)
                .build(),
            Rainforest => base
                .trees(0.88)
                .crown(Crown::Jungle)
                .soil(2)
                .scatter(Scatter::Jungle)
                .build(),
            Savanna => base
                .trees(0.11)
                .crown(Crown::Flat)
                .soil(-1)
                .scatter(Scatter::Dry)
                .build(),
            Swamp => base
                .trees(0.38)
                .crown(Crown::Willow)
                .soil(3)
                .ground(Ground::Mud)
                .scatter(Scatter::Wet)
                .build(),
            Wetland => base
                .trees(0.09)
                .crown(Crown::Willow)
                .soil(2)
                .scatter(Scatter::Wet)
                .build(),
            RiverValley => base
                .trees(0.27)
                .crown(Crown::Mixed)
                .soil(2)
                .ground(Ground::Bank)
                .scatter(Scatter::Reeds)
                .build(),
            AlpineMeadow => base
                .trees(0.046)
                .crown(Crown::Conifer)
                .soil(-2)
                .scatter(Scatter::Flowers)
                .build(),
            Badlands => base
                .trees(0.)
                .crown(Crown::Flat)
                .soil(3)
                .ground(Ground::RedRock)
                .scatter(Scatter::Badlands)
                .richness(1.3)
                .build(),
            RedCanyon => base
                .trees(0.)
                .crown(Crown::Flat)
                .soil(3)
                .ground(Ground::RedRock)
                .scatter(Scatter::Scree)
                .richness(1.65)
                .build(),
            Beach => base
                .trees(0.)
                .crown(Crown::Round)
                .soil(1)
                .ground(Ground::Sand)
                .scatter(Scatter::Beach)
                .build(),
            Desert => base
                .trees(0.)
                .crown(Crown::Round)
                .soil(1)
                .ground(Ground::Sand)
                .scatter(Scatter::Desert)
                .build(),
            ShallowOcean => base
                .trees(0.)
                .crown(Crown::Round)
                .soil(1)
                .ground(Ground::Sand)
                .scatter(Scatter::Aquatic)
                .build(),
            Lake => base
                .trees(0.)
                .crown(Crown::Round)
                .soil(1)
                .ground(Ground::Bank)
                .scatter(Scatter::Aquatic)
                .build(),
            CoralReef => base
                .trees(0.)
                .crown(Crown::Round)
                .soil(1)
                .ground(Ground::Sand)
                .scatter(Scatter::Reef)
                .build(),
            IceCap => base
                .trees(0.)
                .crown(Crown::Conifer)
                .soil(4)
                .ground(Ground::Ice)
                .scatter(Scatter::Bare)
                .build(),
            Glacier => base
                .trees(0.)
                .crown(Crown::Conifer)
                .soil(4)
                .ground(Ground::Ice)
                .scatter(Scatter::Bare)
                .richness(1.3)
                .build(),
            DeepOcean => base
                .trees(0.)
                .crown(Crown::Conifer)
                .soil(0)
                .ground(Ground::Seabed)
                .scatter(Scatter::Bare)
                .build(),
            RockyMountain => base
                .trees(0.)
                .crown(Crown::Conifer)
                .soil(0)
                .ground(Ground::Rock)
                .scatter(Scatter::Scree)
                .richness(1.65)
                .build(),
        }
    }
}
