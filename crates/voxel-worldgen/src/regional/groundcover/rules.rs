//! Ordered species definitions. Channel numbers remain stable across edits.
use super::{Patch, Rule, Trial, habitat::Niche};

impl Patch {
    /// A value of one for the background skips the noise lookup entirely.
    const UNIFORM: Self = Self::new(1., 1., 0.);

    /// Convert occupied tails of the signed noise distribution to an absolute cutoff.
    const fn new(background: f32, wavelength: f64, tails: f64) -> Self {
        Self {
            background,
            wavelength,
            threshold: 1. - tails,
        }
    }
}

impl Rule<&'static str> {
    /// Keep the reference channel independent from the position in this compact table.
    const fn new(
        species: &'static str,
        channel: u8,
        peak: f32,
        niche: Niche,
        patch: Patch,
    ) -> Self {
        Self {
            species,
            trial: Trial {
                channel,
                peak,
                niche,
            },
            patch,
        }
    }
}

// First success wins. Keep flower trials ahead of the more abundant grasses.
// The gaps belong to non-plant resources and must not shift the noise fields.
pub(super) const LAND: &[Rule<&str>] = {
    use Niche::*;
    let flower = Patch::new(0., 100., 0.10);
    let cold = Patch::new(0., 48., 0.20);
    let green = Patch::new(0.3, 64., 0.30);
    let river = Patch::new(0.2, 128., 0.5);
    &[
        Rule::new("BlueFlower", 0, 0.0256, Blue, Patch::new(0., 256., 0.25)),
        Rule::new("PinkFlower", 1, 0.035, Pink, flower),
        Rule::new("PurpleFlower", 2, 0.035, Purple, flower),
        Rule::new("RedFlower", 3, 0.035, Red, flower),
        Rule::new("WhiteFlower", 4, 0.035, Pink, flower),
        Rule::new("YellowFlower", 5, 0.035, Yellow, flower),
        Rule::new("Cotton", 6, 0.020, Cotton, Patch::new(0., 128., 0.30)),
        Rule::new("Sunflower", 7, 0.035, Pink, Patch::new(0., 100., 0.15)),
        Rule::new("WildFlax", 8, 0.060, Flax, Patch::new(0., 100., 0.15)),
        Rule::new("LingonBerry", 9, 0.00025, Berry, Patch::UNIFORM),
        Rule::new("LeafyPlant", 10, 0.004, Leaf, Patch::UNIFORM),
        Rule::new(
            "JungleLeafyPlant",
            11,
            0.032,
            Jungle,
            Patch::new(0.15, 64., 0.2),
        ),
        Rule::new("Fern", 12, 0.00025, Fern, Patch::new(0., 64., 0.2)),
        Rule::new(
            "JungleFern",
            13,
            0.020,
            JungleFern,
            Patch::new(0., 84., 0.35),
        ),
        Rule::new("Blueberry", 14, 0.00003, Blueberry, Patch::UNIFORM),
        Rule::new("ShortGrass", 24, 0.150, Short, green),
        Rule::new("ShortGrass", 25, 0.050, SnowGrass, cold),
        Rule::new("MediumGrass", 26, 0.120, Medium, green),
        Rule::new("LongGrass", 27, 0.150, Long, Patch::new(0.1, 48., 0.30)),
        Rule::new("LongGrass", 28, 0.025, SnowGrass, cold),
        Rule::new(
            "JungleRedGrass",
            29,
            0.035,
            RedGrass,
            Patch::new(0., 128., 0.25),
        ),
        Rule::new("TaigaGrass", 30, 0.100, Cold, cold),
        Rule::new("Moonbell", 31, 0.003, Cold, cold),
        Rule::new(
            "SavannaGrass",
            32,
            0.250,
            Savanna,
            Patch::new(0.15, 64., 0.2),
        ),
        Rule::new(
            "TallSavannaGrass",
            33,
            0.150,
            Savanna,
            Patch::new(0.1, 48., 0.2),
        ),
        Rule::new(
            "RedSavannaGrass",
            34,
            0.120,
            Savanna,
            Patch::new(0.15, 48., 0.25),
        ),
        Rule::new(
            "SavannaBush",
            35,
            0.040,
            Savanna,
            Patch::new(0.1, 96., 0.15),
        ),
        Rule::new("Pyrebloom", 37, 0.00001, Desert, Patch::UNIFORM),
        Rule::new("Reed", 64, 0.2, Bank, river),
        Rule::new("Bamboo", 65, 0.0028, Bank, river),
    ]
};

// Submerged roots are visual overlays. They never replace the water itself.
pub(super) const WATER: &[Rule<&str>] = {
    use Niche::*;
    let deep = Patch::new(0., 100., 0.15);
    let kelp = Patch::new(0., 500., 0.75);
    &[
        Rule::new("GrassBlue", 47, 0.025, DeepGrass, deep),
        Rule::new("Seagrass", 48, 0.030, Seagrass, Patch::new(0., 150., 0.30)),
        Rule::new("Seagrass", 49, 0.060, Coast, Patch::new(0., 150., 0.40)),
        Rule::new("SeaweedTemperate", 50, 0.005, TemperateWeed, kelp),
        Rule::new("SeaweedTropical", 51, 0.005, TropicalWeed, kelp),
        Rule::new("SeaGrapes", 52, 0.025, Algae, deep),
        Rule::new("WavyAlgae", 53, 0.025, Algae, deep),
        Rule::new("GiantKelp", 56, 0.022, GiantKelp, Patch::new(0., 200., 0.4)),
        Rule::new("BullKelp", 57, 0.030, BullKelp, Patch::new(0., 75., 0.3)),
        Rule::new("Reed", 63, 0.100, Riverbed, Patch::new(0.2, 128., 0.5)),
    ]
};
