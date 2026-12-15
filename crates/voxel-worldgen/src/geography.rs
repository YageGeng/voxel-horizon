//! Terrain and climate results shared by the simulation and presentation.
use serde::Deserialize;

use std::collections::BTreeMap;
pub use voxel_chunk::Biome;

/// The surface water occupying a world column.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaterBody {
    /// Standing inland water at a basin outlet.
    Lake,
    /// Connected headwaters, tributaries, or trunk channel.
    River,
    /// Open coastal water sharing the configured sea level.
    Ocean,
}

/// Exterior ground and waterline sampled together at the same horizontal coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainSurface {
    /// Height of the exposed ground, including the roof over a river cave.
    pub ground: i32,
    /// Kind and inclusive level of the water, which may lie below the ground.
    pub water: Option<(WaterBody, i32)>,
}

impl TerrainSurface {
    /// Highest occupied natural cell before trees and ground cover. A buried
    /// water level must never lower the floor used for placement or culling.
    #[must_use]
    pub fn top(self) -> i32 {
        self.water.map_or(self.ground, |(_, y)| self.ground.max(y))
    }
}

/// Grass, foliage and water sRGB swatches shared throughout one biome.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BiomeColors {
    /// Grass, ferns and reeds.
    pub grass: [u8; 3],
    /// Tree leaves.
    pub foliage: [u8; 3],
    /// Water surfaces.
    pub water: [u8; 3],
}

impl From<BiomeColors> for [[u8; 3]; 3] {
    /// The palette columns follow the grass, foliage and water texture roles.
    fn from(colors: BiomeColors) -> Self {
        [colors.grass, colors.foliage, colors.water]
    }
}

/// Resolve human-readable names once at pack load. Sampling is a direct palette lookup.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(try_from = "BTreeMap<Biome,BiomeColors>")]
pub struct BiomePalette([BiomeColors; Biome::ALL.len()]);

impl TryFrom<BTreeMap<Biome, BiomeColors>> for BiomePalette {
    type Error = String;
    /// Require complete palettes to prevent silent fallback to a single plains tint.
    fn try_from(source: BTreeMap<Biome, BiomeColors>) -> Result<Self, String> {
        let mut entries = Vec::with_capacity(Biome::ALL.len());
        for biome in Biome::ALL {
            entries.push(*source.get(&biome).ok_or_else(|| {
                format!("missing biome colors for {biome:?}")
            })?);
        }
        Ok(Self(entries.try_into().expect("fixed biome count")))
    }
}

impl std::ops::Index<Biome> for BiomePalette {
    type Output = BiomeColors;
    /// The validated palette has exactly one entry per wire identifier.
    fn index(&self, kind: Biome) -> &BiomeColors {
        self.0.get(kind as usize).expect("complete palette")
    }
}
