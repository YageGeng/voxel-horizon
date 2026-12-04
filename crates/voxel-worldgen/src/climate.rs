//! Temperature and humidity of a column: its biome, and colors blended across biome edges.

use serde::Deserialize;

use crate::{Biome, TerrainGenerator};

/// Grass, foliage and water sRGB colors of one biome, or of a blend of several.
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
    /// Grass, foliage and water, in `BiomeTint` code order.
    fn from(colors: BiomeColors) -> Self {
        [colors.grass, colors.foliage, colors.water]
    }
}

/// Colors of each biome, mixed by climate near biome edges.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BiomePalette {
    /// Plains colors.
    pub plains: BiomeColors,
    /// Forest colors.
    pub forest: BiomeColors,
    /// Desert colors.
    pub desert: BiomeColors,
    /// Snowy colors.
    pub snowy: BiomeColors,
}

impl BiomePalette {
    /// Colors at `climate`: every channel mixed by the biome weights, so they change smoothly
    /// wherever the climate does.
    pub(crate) fn blend(&self, climate: Climate) -> BiomeColors {
        let biomes = [&self.plains, &self.forest, &self.desert, &self.snowy];
        let weights = climate.weights();
        let mix = |pick: fn(&BiomeColors) -> [u8; 3]| {
            let mut sum = [0_f32; 3];
            for (colors, weight) in biomes.iter().zip(weights) {
                for (total, value) in sum.iter_mut().zip(pick(colors)) {
                    *total += weight * f32::from(value);
                }
            }
            sum.map(|value| {
                #[expect(
                    clippy::cast_sign_loss,
                    reason = "the value is clamped to 0..=255"
                )]
                let byte = value.round().clamp(0., 255.) as u8;
                byte
            })
        };
        BiomeColors {
            grass: mix(|c| c.grass),
            foliage: mix(|c| c.foliage),
            water: mix(|c| c.water),
        }
    }
}

/// Climate noise of one column, both values in about `-1..=1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Climate {
    pub(crate) temperature: f32,
    pub(crate) humidity: f32,
}

impl Climate {
    /// Colder columns are snowy.
    const SNOWY_BELOW: f32 = -0.3;
    /// Warmer columns that are also dry are desert.
    const DESERT_ABOVE: f32 = 0.35;
    /// Humidity below which a warm column is desert.
    const DESERT_DRIER_THAN: f32 = 0.;
    /// Wetter temperate columns are forest.
    const FOREST_ABOVE: f32 = 0.20;
    /// Half-width of the climate band over which colors cross from one biome to the next.
    /// Slightly wider than [`Self::JITTER`], so interleaved edge surfaces already share a
    /// mid-way color.
    const BLEND: f32 = 0.15;
    /// Largest shift edge noise applies before the thresholds, interleaving biome surfaces
    /// along their edges.
    const JITTER: f32 = 0.10;
    /// Half-width of the humidity band, centered on [`Self::FOREST_ABOVE`], over which tree
    /// density rises from plains groves to full forest cover.
    const TREE_EDGE: f32 = 0.13;
    /// Tree density of dry grassland, relative to the configured tree chance.
    const PLAINS_TREES: f32 = 0.24;

    /// Biome whose thresholds this climate falls in.
    pub(crate) fn biome(self) -> Biome {
        if self.temperature < Self::SNOWY_BELOW {
            Biome::Snowy
        } else if self.temperature > Self::DESERT_ABOVE
            && self.humidity < Self::DESERT_DRIER_THAN
        {
            Biome::Desert
        } else if self.humidity > Self::FOREST_ABOVE {
            Biome::Forest
        } else {
            Biome::Plains
        }
    }

    /// Tree density of grassland at this climate: sparse groves on plains, rising smoothly
    /// across the forest threshold to [`TerrainGenerator::MAX_TREE_DENSITY`].
    pub(crate) fn tree_density(self) -> f32 {
        let edge = ((self.humidity - Self::FOREST_ABOVE + Self::TREE_EDGE)
            / (2. * Self::TREE_EDGE))
            .clamp(0., 1.);
        let cover = edge * edge * (3. - 2. * edge);
        Self::PLAINS_TREES
            + (TerrainGenerator::MAX_TREE_DENSITY - Self::PLAINS_TREES) * cover
    }

    /// This climate shifted by edge noise `edge` in `-1..=1`: warmer and drier where it is
    /// positive, so neighboring columns near a threshold fall on either side of it.
    pub(crate) fn jittered(self, edge: f32) -> Self {
        let shift = Self::JITTER * edge.clamp(-1., 1.);
        Self {
            temperature: self.temperature + shift,
            humidity: self.humidity - shift,
        }
    }

    /// Weights of plains, forest, desert and snowy, summing to one: one-hot inside a biome
    /// and smooth across each threshold.
    pub(crate) fn weights(self) -> [f32; 4] {
        // Smoothstep from 0 at `edge - BLEND` to 1 at `edge + BLEND`; a negative `sign`
        // ramps the other way.
        let ramp = |value: f32, edge: f32, sign: f32| {
            let t = ((sign * (value - edge) + Self::BLEND)
                / (2. * Self::BLEND))
                .clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let snowy = ramp(self.temperature, Self::SNOWY_BELOW, -1.);
        let desert = (1. - snowy)
            * ramp(self.temperature, Self::DESERT_ABOVE, 1.)
            * ramp(self.humidity, Self::DESERT_DRIER_THAN, -1.);
        let temperate = 1. - snowy - desert;
        let forest = temperate * ramp(self.humidity, Self::FOREST_ABOVE, 1.);
        [temperate - forest, forest, desert, snowy]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distinct colors per biome, so a blend shows which biomes it draws from.
    fn palette() -> BiomePalette {
        let colors = |v: u8| BiomeColors {
            grass: [v, 0, 0],
            foliage: [0, v, 0],
            water: [0, 0, v],
        };
        BiomePalette {
            plains: colors(40),
            forest: colors(100),
            desert: colors(200),
            snowy: colors(250),
        }
    }

    /// Climate at (`temperature`, `humidity`).
    fn at(temperature: f32, humidity: f32) -> Climate {
        Climate {
            temperature,
            humidity,
        }
    }

    /// Inside a biome its weight is one and the blend is its own color; weights always sum
    /// to one.
    #[test]
    fn biome_interiors_keep_their_own_colors() {
        let palette = palette();
        for (climate, biome, colors) in [
            (at(0., -0.5), Biome::Plains, palette.plains),
            (at(0., 0.6), Biome::Forest, palette.forest),
            (at(0.8, -0.5), Biome::Desert, palette.desert),
            (at(-0.8, 0.6), Biome::Snowy, palette.snowy),
        ] {
            assert_eq!(climate.biome(), biome);
            assert_eq!(palette.blend(climate), colors, "{biome:?}");
        }
        for t in -10..=10 {
            for m in -10..=10 {
                let sum: f32 =
                    at(t as f32 / 10., m as f32 / 10.).weights().iter().sum();
                assert!((sum - 1.).abs() < 1e-5, "{t} {m}: {sum}");
            }
        }
    }

    /// Crossing every threshold in small climate steps changes no channel by more than a few
    /// levels, and the far side reaches the next biome's color.
    #[test]
    fn colors_change_smoothly_across_thresholds() {
        let palette = palette();
        // Each path is at most 1.1 long, so steps stay near 0.001.
        let steps = 1000;
        for (from, to) in [
            (at(-0.5, -0.5), at(0.6, -0.5)),
            (at(0.6, -0.5), at(0.6, 0.5)),
            (at(0., -0.5), at(0., 0.6)),
            (at(-0.5, 0.6), at(0., 0.6)),
        ] {
            let mut previous = palette.blend(from);
            for i in 1..=steps {
                let k = i as f32 / steps as f32;
                let colors = palette.blend(at(
                    from.temperature + k * (to.temperature - from.temperature),
                    from.humidity + k * (to.humidity - from.humidity),
                ));
                for (a, b) in [
                    (previous.grass, colors.grass),
                    (previous.foliage, colors.foliage),
                    (previous.water, colors.water),
                ] {
                    for (x, y) in a.into_iter().zip(b) {
                        assert!(
                            x.abs_diff(y) <= 4,
                            "{from:?} -> {to:?} at {k}"
                        );
                    }
                }
                previous = colors;
            }
            assert_eq!(previous, palette.blend(to));
        }
    }

    /// Edge noise moves the biome only within the jitter of a threshold.
    #[test]
    fn jitter_changes_biomes_only_near_thresholds() {
        for t in -100..=100 {
            for m in -100..=100 {
                let climate = at(t as f32 / 100., m as f32 / 100.);
                let near = [
                    climate.temperature - Climate::SNOWY_BELOW,
                    climate.temperature - Climate::DESERT_ABOVE,
                    climate.humidity - Climate::DESERT_DRIER_THAN,
                    climate.humidity - Climate::FOREST_ABOVE,
                ]
                .iter()
                .any(|d| d.abs() <= Climate::JITTER);
                for edge in [-1., 1.] {
                    if !near {
                        assert_eq!(
                            climate.jittered(edge).biome(),
                            climate.biome()
                        );
                    }
                }
            }
        }
    }
}
