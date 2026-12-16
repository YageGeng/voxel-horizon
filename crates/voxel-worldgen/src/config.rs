//! Worldgen settings loaded from `data/<ns>/worldgen/settings.json`.

use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    fmt,
    ops::{Deref, DerefMut},
};
use typed_builder::TypedBuilder;
use voxel_block::ResourceLocation;

use crate::WorldgenError;

/// Selects the terrain algorithm whose output a content pack expects.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GeneratorVersion {
    /// Bounded uplift, drainage and erosion sampled in unbounded world coordinates.
    #[default]
    Regional,
}

/// Noise parameters and block choices for terrain generation.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenConfig {
    /// Terrain algorithm required by this pack.
    #[builder(default)]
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
    /// Width of the cave contour band. Zero disables tunnels.
    pub cave_threshold: f32,
    /// Caves stay at least this many blocks below the surface.
    pub cave_min_depth: i32,
    /// Density multiplier for the region’s climate-dependent tree candidates.
    pub tree_chance: f32,
    /// Omit all sites together so minimal packs need no construction materials.
    #[builder(default, setter(strip_option))]
    pub ruins: Option<RuinLayouts>,
    /// Exposed cave-floor ores, in descending priority when rules match the same cell.
    pub ores: Vec<OreConfig>,
    /// Block names used by the generator.
    pub blocks: WorldgenBlocks,
    /// Grass, foliage and water colors per biome; omission keeps every block's fixed tints.
    #[builder(default, setter(strip_option))]
    pub biome_colors: Option<crate::BiomePalette>,
}

/// Packs may add any of the new plans to the original cottage and bridgehead.
/// Preserve ordered access while rejecting duplicate names at the JSON boundary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuinLayouts(BTreeMap<RuinKind, Vec<Vec<String>>>);

impl Deref for RuinLayouts {
    type Target = BTreeMap<RuinKind, Vec<Vec<String>>>;

    /// Expose the ordered plans to the compiler without copying their rows.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for RuinLayouts {
    /// Keep programmatic edits keyed by the same closed set of layout names.
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'de> Deserialize<'de> for RuinLayouts {
    /// Check each key before decoding its value so a later plan cannot hide an earlier one.
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct UniqueLayouts;

        impl<'de> Visitor<'de> for UniqueLayouts {
            type Value = RuinLayouts;

            /// Describe the required object when a pack supplies another JSON type.
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of unique ruin layouts")
            }

            /// Let Serde validate the typed name, then insert each layout exactly once.
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut plans = RuinLayouts::default();
                while let Some(kind) = map.next_key::<RuinKind>()? {
                    let Entry::Vacant(entry) = plans.entry(kind) else {
                        return Err(M::Error::duplicate_field(kind.shape().0));
                    };
                    entry.insert(map.next_value()?);
                }
                Ok(plans)
            }
        }

        input.deserialize_map(UniqueLayouts)
    }
}

/// Only these silhouettes have bounded placement rules and validated dimensions.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RuinKind {
    Cottage,
    Bridgehead,
    Watchtower,
    Longhouse,
    Enclosure,
    Well,
    Gateway,
    StandingStones,
    Terrace,
    Chimney,
}

impl WorldgenConfig {
    /// Validate the regional sampler directly. Frequencies above one cycle per block alias.
    pub(crate) fn validate_frequencies(&self) -> Result<(), WorldgenError> {
        for (field, value) in [
            ("continent_frequency", self.continent_frequency),
            ("detail_frequency", self.detail_frequency),
            ("mountain_frequency", self.mountain_frequency),
            ("biome_frequency", self.biome_frequency),
            ("cave_frequency", self.cave_frequency),
        ] {
            if !(-1.0..=1.0).contains(&value) {
                return Err(WorldgenError::InvalidFrequency {
                    field,
                    details: format!("expected -1..=1, got {value}"),
                });
            }
        }
        if self.height_spline.is_empty()
            || self.height_spline.iter().flatten().any(|n| !n.is_finite())
            || self
                .height_spline
                .windows(2)
                .any(|pair| matches!(pair, [a, b] if a[0] >= b[0]))
        {
            return Err(WorldgenError::InvalidSettings {
                details: "height spline requires finite points with increasing coordinates".into(),
            });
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
    /// Stable placement salt. Omission hashes the block path.
    /// Use distinct salts for independent rules placing the same block, or set a
    /// fixed salt to preserve placement across block renames.
    #[builder(default, setter(strip_option))]
    pub salt: Option<u32>,
    /// Lowest world y.
    pub min_y: i32,
    /// Highest world y.
    pub max_y: i32,
    /// Chance per cave floor in range.
    pub chance: f32,
}

/// One fixed material and its vertical thickness in the repeating canyon sequence.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Stratum {
    pub block: ResourceLocation,
    pub thickness: std::num::NonZeroU8,
}

/// Independent inventory and terrain identities for a species.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TreeBlocks {
    pub log: ResourceLocation,
    pub leaves: ResourceLocation,
}

/// Block ids for each terrain role.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenBlocks {
    /// Plains surface.
    pub grass: ResourceLocation,
    /// Species variants on the optional ground-cover block.
    #[builder(default)]
    pub flora: Option<ResourceLocation>,
    /// Soil under grass.
    pub dirt: ResourceLocation,
    /// Bedrock-free underground filler.
    pub stone: ResourceLocation,
    /// Bottom-to-top bands. Minimal packs can omit them and keep ordinary stone.
    #[serde(default)]
    #[builder(default)]
    pub strata: Vec<Stratum>,
    /// Desert surface and soil.
    pub sand: ResourceLocation,
    /// Surface at or above the snow line.
    pub snow: ResourceLocation,
    /// Optional solid glacial material. Minimal packs can reuse snow.
    #[builder(default)]
    pub ice: Option<ResourceLocation>,
    /// Each species needs a distinct trunk and leaf block whenever trees are enabled.
    #[builder(default)]
    #[serde(default)]
    pub woodland: std::collections::BTreeMap<String, TreeBlocks>,
    /// Block for still water, required when a sea level is configured.
    #[builder(default, setter(strip_option))]
    pub water: Option<ResourceLocation>,
}

#[cfg(test)]
mod tests {
    use super::WorldgenConfig;
    use voxel_block::FromJson;

    /// Excessive spatial frequencies must name the offending pack setting.
    #[test]
    fn unsafe_frequencies_identify_the_pack_field() {
        let pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        for (field, frequency) in [
            ("continent_frequency", 1.01),
            ("continent_frequency", -1.1),
            ("detail_frequency", 1.45),
            ("mountain_frequency", 1.73),
            ("biome_frequency", -1.29),
            ("cave_frequency", 1.76),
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

    /// Reject retired terrain fields and require the generator selected by the pack.
    #[test]
    fn generation_version_is_checked_on_load() {
        let mut pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let mut obsolete = pack.clone();
        obsolete["blocks"]["pickups"] =
            serde_json::json!(["rock", "fallen_branch"]);
        assert!(
            serde_json::from_value::<WorldgenConfig>(obsolete)
                .unwrap_err()
                .to_string()
                .contains("pickups")
        );
        pack.as_object_mut().unwrap().remove("generator_version");
        assert!(
            serde_json::from_value::<WorldgenConfig>(pack.clone())
                .unwrap_err()
                .to_string()
                .contains("generator_version")
        );
        for version in ["v1", "v2", "v3", "veloren"] {
            pack["generator_version"] = version.into();
            let err = serde_json::from_value::<WorldgenConfig>(pack.clone())
                .unwrap_err();
            assert!(err.to_string().contains(version), "{err}");
        }
    }
}
