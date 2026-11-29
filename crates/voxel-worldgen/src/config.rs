//! Worldgen settings loaded from `data/<ns>/worldgen/settings.json`.

use serde::Deserialize;
use typed_builder::TypedBuilder;
use voxel_block::ResourceLocation;

/// Noise parameters and block choices for terrain generation.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenConfig {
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
    /// Ores replacing stone.
    pub ores: Vec<OreConfig>,
    /// Block names used by the generator.
    pub blocks: WorldgenBlocks,
}

impl WorldgenConfig {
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
                }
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
    /// Lowest world y.
    pub min_y: i32,
    /// Highest world y.
    pub max_y: i32,
    /// Chance per stone cell in range.
    pub chance: f32,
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
    /// Surface at or above the snow line.
    pub snow: ResourceLocation,
    /// Tree trunk (default state, vertical).
    pub log: ResourceLocation,
    /// Tree canopy.
    pub leaves: ResourceLocation,
}
