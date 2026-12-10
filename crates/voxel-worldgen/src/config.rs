//! Worldgen settings loaded from `data/<ns>/worldgen/settings.json`.

use serde::Deserialize;
use typed_builder::TypedBuilder;
use voxel_block::ResourceLocation;
use voxel_chunk::{Chunk, ChunkPos};

use crate::WorldgenError;
use crate::noise::TerrainNoise;

/// Selects the terrain algorithm whose output a content pack expects.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GeneratorVersion {
    /// Terrain with independent seas and lake- or ocean-draining watersheds.
    #[default]
    V2,
}

/// Noise parameters and block choices for terrain generation.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenConfig {
    /// An omitted version selects the current watershed generator; unsupported versions fail while loading the pack.
    #[builder(default)]
    #[serde(default)]
    pub generator_version: GeneratorVersion,
    /// World seed.
    pub seed: i32,
    /// Frequency of the large-scale continent noise.
    pub continent_frequency: f32,
    /// Frequency of small surface detail.
    pub detail_frequency: f32,
    /// Frequency of ridged mountain noise.
    pub mountain_frequency: f32,
    /// Frequency of temperature and humidity noise.
    pub biome_frequency: f32,
    /// `(noise, height)` points sorted by noise, linearly interpolated.
    pub height_spline: Vec<[f32; 2]>,
    /// Surface height from which the top block is snow.
    pub snow_line: i32,
    /// Highest water block in an exposed column. Omission keeps the terrain dry.
    #[builder(default, setter(strip_option))]
    pub sea_level: Option<i32>,
    /// Number of soil blocks under the surface block.
    pub dirt_depth: i32,
    /// Frequency of the cave noises.
    pub cave_frequency: f32,
    /// Caves open where both cave noises are within this of zero.
    pub cave_threshold: f32,
    /// Caves stay at least this many blocks below the surface.
    pub cave_min_depth: i32,
    /// Chance per plains grass column to grow a tree.
    pub tree_chance: f32,
    /// Ores replacing stone, in descending priority when rules match the same cell.
    pub ores: Vec<OreConfig>,
    /// Block names used by the generator.
    pub blocks: WorldgenBlocks,
    /// Ground cover in grasslands, woodlands and on freshwater banks.
    #[builder(default, setter(strip_option))]
    pub habitats: Option<HabitatBlocks>,
    /// Loose stones scattered over dry ground; omission leaves the ground clear.
    #[builder(default, setter(strip_option))]
    pub loose: Option<LooseBlocks>,
    /// Grass, foliage and water colors per biome; omission keeps every block's fixed tints.
    #[builder(default, setter(strip_option))]
    pub biome_colors: Option<crate::BiomePalette>,
}

impl WorldgenConfig {
    /// Checks that every configured noise field can sample the full world.
    pub(crate) fn validate_frequencies(&self) -> Result<(), WorldgenError> {
        // The positive cave halo reaches MAX + 1, the same magnitude as MIN.
        // FastNoiseLite's negative fast_floor subtracts one after casting to i32.
        // Leave eight f32 epsilons for rounding through the coordinate transforms
        // and the final bound conversion. Octave doubling is exact in binary.
        const WORLD_RADIUS: f64 = -(i32::MIN as f64);
        const SAFE_LATTICE: f64 =
            WORLD_RADIUS * (1.0 - 8.0 * f32::EPSILON as f64);
        let limit_2d = |octaves, warp: f32| {
            // Simplex skew adds (x + z) * (sqrt(3) - 1) / 2 to both axes.
            // The detail warp also samples this lattice once before displacing the input.
            let radius = WORLD_RADIUS + f64::from(warp);
            (SAFE_LATTICE
                / (radius * 3.0_f64.sqrt() * 2.0_f64.powi(octaves - 1)))
                as f32
        };
        // For the shallow Y range, the largest rotated component is (2x - y + 2z) / 3.
        // Include the cave grid's outer sample plane at the world's exclusive top.
        let vertical =
            f64::from(ChunkPos::MAX_Y.max(-ChunkPos::MIN_Y) * Chunk::SIZE);
        let cave_limit =
            (SAFE_LATTICE / ((4.0 * WORLD_RADIUS + vertical) / 3.0)) as f32;
        for (field, value, limit) in [
            (
                "continent_frequency",
                self.continent_frequency,
                limit_2d(TerrainNoise::CONTINENT_OCTAVES, 0.0),
            ),
            (
                "detail_frequency",
                self.detail_frequency,
                limit_2d(
                    TerrainNoise::DETAIL_OCTAVES,
                    TerrainNoise::DETAIL_WARP_DISTANCE,
                ),
            ),
            (
                "mountain_frequency",
                self.mountain_frequency,
                limit_2d(TerrainNoise::MOUNTAIN_OCTAVES, 0.0),
            ),
            (
                "biome_frequency",
                self.biome_frequency,
                limit_2d(TerrainNoise::BIOME_OCTAVES, 0.0),
            ),
            ("cave_frequency", self.cave_frequency, cave_limit),
        ] {
            // Range containment rejects NaN and permits both signs, including zero.
            if !(-limit..=limit).contains(&value) {
                let error = WorldgenError::InvalidFrequency {
                    field,
                    details: format!(
                        "expected a finite frequency in {}..={limit}, got {value}",
                        -limit
                    ),
                };
                tracing::error!("{}", error);
                return Err(error);
            }
        }
        Ok(())
    }

    /// Maps continent noise to a base height through `height_spline`.
    #[must_use]
    pub fn spline_height(&self, noise: f32) -> f32 {
        let points = &self.height_spline;
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return 0.0;
        };
        if noise <= first[0] {
            return first[1];
        }
        points
            .windows(2)
            .find_map(|pair| match pair {
                [a, b] if noise <= b[0] => {
                    let t = (noise - a[0]) / (b[0] - a[0]).max(f32::EPSILON);
                    Some(a[1] + (b[1] - a[1]) * t)
                },
                _ => None,
            })
            .unwrap_or(last[1])
    }
}

/// One ore and where it may replace stone.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct OreConfig {
    /// Ore block id.
    pub block: ResourceLocation,
    /// Stable placement salt. Omission uses 32-bit FNV-1a of the full block id.
    /// Use distinct salts for independent rules placing the same block, or set a
    /// legacy rule's salt to its original zero-based index to retain its rolls.
    #[builder(default, setter(strip_option))]
    pub salt: Option<u32>,
    /// Lowest world y.
    pub min_y: i32,
    /// Highest world y.
    pub max_y: i32,
    /// Chance per stone cell in range.
    pub chance: f32,
}

impl OreConfig {
    /// Only nonempty ore bands overlapping valid terrain can contribute a placement.
    pub(crate) fn can_generate(&self) -> bool {
        let bottom = self.min_y.max(ChunkPos::MIN_Y * Chunk::SIZE);
        let top = self.max_y.min(ChunkPos::MAX_Y * Chunk::SIZE - 1);
        self.chance > 0.0 && bottom <= top
    }
}

/// Ground cover placed by habitat, named in content and resolved at load.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct HabitatBlocks<T = ResourceLocation> {
    /// Low tufts forming the bulk of open grassland.
    pub short_grass: T,
    /// Knee-high tufts mixed into open grassland.
    pub tall_grass: T,
    /// Clustered flowers in unshaded grassland.
    pub flower: T,
    /// Taller flowering grass in dense patches.
    pub seed_grass: T,
    /// Broad-leaved ground cover beneath tree crowns.
    pub fern: T,
    /// Fallen wood beneath tree crowns; packs without this role keep their old forest floor.
    #[builder(default)]
    pub fallen_branch: Option<T>,
    /// Tall vegetation at exposed freshwater margins.
    pub reed: T,
    /// Enables dense mixed ground cover on sunlit inland grass when supplied by the pack.
    #[builder(default)]
    pub meadow: Option<MeadowBlocks<T>>,
}

/// Plants that form distinct low and tall stands among the common grasses.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MeadowBlocks<T = ResourceLocation> {
    /// Low broad-leaf ground cover.
    pub clover: T,
    /// Flat-topped wildflowers scattered through patches of clover.
    pub yarrow: T,
    /// Coarse upright grass growing in clumps.
    pub tussock: T,
}

/// Loose stones lying on dry ground, named in content and resolved at load: rocks anywhere,
/// flint only by the water, each in small clusters per 8×8 cell.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct LooseBlocks<T = ResourceLocation> {
    /// Rocks on grass, sand and snow.
    pub rock: T,
    /// Flint on the shore.
    pub flint: T,
    /// Chance in `0..=1` that an 8×8 cell holds a cluster of rocks.
    pub rock_chance: f32,
    /// Chance in `0..=1` that an 8×8 cell holds a cluster of flint, where it reaches the shore.
    pub flint_chance: f32,
}

/// Trunk and canopy blocks of one tree species, named in content and resolved at load.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TreeBlocks<T = ResourceLocation> {
    /// Trunk (default state, vertical).
    pub log: T,
    /// Canopy.
    pub leaves: T,
}

/// Block ids for each terrain role.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenBlocks {
    /// Plains surface.
    pub grass: ResourceLocation,
    /// Snowy biome surface below the snow line.
    pub snowy_grass: ResourceLocation,
    /// Soil under grass.
    pub dirt: ResourceLocation,
    /// Bedrock-free underground filler.
    pub stone: ResourceLocation,
    /// Desert surface and soil.
    pub sand: ResourceLocation,
    /// Enables coastal sand and gravel deposits when a sea level is configured.
    #[builder(default, setter(strip_option))]
    pub gravel: Option<ResourceLocation>,
    /// Surface at or above the snow line.
    pub snow: ResourceLocation,
    /// Tree trunk (default state, vertical).
    pub log: ResourceLocation,
    /// Tree canopy.
    pub leaves: ResourceLocation,
    /// Enables birches, mixed into forests among the trees built from `log` and `leaves`.
    #[builder(default, setter(strip_option))]
    pub birch: Option<TreeBlocks>,
    /// Block for still water, required when a sea level is configured.
    #[builder(default, setter(strip_option))]
    pub water: Option<ResourceLocation>,
}

#[cfg(test)]
mod tests {
    use super::{GeneratorVersion, WorldgenConfig};
    use voxel_block::FromJson;

    /// Excessive octave or rotated lattice coordinates must name the offending pack setting.
    #[test]
    fn unsafe_frequencies_identify_the_pack_field() {
        let pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        for (field, frequency) in [
            ("continent_frequency", 1.0),
            ("continent_frequency", -0.073),
            ("detail_frequency", 0.145),
            ("mountain_frequency", 0.073),
            ("biome_frequency", -0.29),
            ("cave_frequency", 0.76),
        ] {
            let mut pack = pack.clone();
            pack[field] = frequency.into();
            let config =
                serde_json::from_value::<WorldgenConfig>(pack).unwrap();
            let err = config.validate_frequencies().expect_err(field);
            assert!(err.to_string().contains(field), "{err}");
        }
    }

    /// Programmatic callers may supply non-finite numbers even though JSON cannot encode them.
    #[test]
    fn nonfinite_frequencies_are_rejected() {
        let mut config = WorldgenConfig::from_json(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        for frequency in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
            config.cave_frequency = frequency;
            let err = config.validate_frequencies().unwrap_err();
            assert!(err.to_string().contains("cave_frequency"), "{err}");
        }
    }

    /// Unversioned packs select the current generator; retired and future versions report an error.
    #[test]
    fn generation_version_is_checked_on_load() {
        let mut pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        pack.as_object_mut().unwrap().remove("generator_version");
        let config =
            serde_json::from_value::<WorldgenConfig>(pack.clone()).unwrap();
        assert_eq!(config.generator_version, GeneratorVersion::V2);
        for version in ["v1", "v3"] {
            pack["generator_version"] = version.into();
            let err = serde_json::from_value::<WorldgenConfig>(pack.clone())
                .unwrap_err();
            assert!(err.to_string().contains(version), "{err}");
        }
    }
}
