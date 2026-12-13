//! Resolve continuous climate into ecological niches after drainage, before placing vegetation.
use super::field::{hash, noise};
use crate::{
    Biome, BiomeColors, BiomePalette, TerrainSurface, WaterBody, WorldgenConfig,
};
use glam::{I64Vec2, Vec3};
use typed_builder::TypedBuilder;

/// Sample once for the terrain, its tree roots and the colors sent to clients.
#[derive(Clone, Copy, TypedBuilder)]
pub(super) struct Climate {
    pub temperature: f32,
    pub moisture: f32,
    pub altitude: f32,
    pub slope: f32,
    pub hardness: f32,
    pub bank: f32,
}

/// Ordered fractional coverage leaves the remaining weight for lower-priority habitats.
/// Ground selection uses a patchy threshold, whereas pigments use the continuous weights.
#[derive(TypedBuilder)]
struct Transition<'a> {
    #[builder(default)]
    palette: Option<&'a BiomePalette>,
    #[builder(default)]
    layers: [Vec3; 3],
    #[builder(default)]
    coverage: f32,
    #[builder(default)]
    selected: Biome,
    pick: f32,
}

/// A smooth transition from zero to full coverage in the sampled physical quantity.
#[derive(Clone, Copy)]
struct Band(f32, f32);

impl Band {
    /// Keep both endpoints flat so a neighboring band never introduces a slope discontinuity.
    #[inline]
    fn weight(self, value: f32) -> f32 {
        let t = ((value - self.0) / (self.1 - self.0)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

impl Transition<'_> {
    /// Choose a material once, continuing to mix the pigments of all overlapping habitats.
    fn add(&mut self, kind: Biome, fraction: f32) {
        if fraction > 0. && self.coverage < 1. {
            let weight = (1. - self.coverage) * fraction;
            if self.coverage < self.pick && self.pick <= self.coverage + weight
            {
                self.selected = kind;
            }
            self.coverage += weight;
            if let Some(palette) = self.palette {
                let colors: [[u8; 3]; 3] = palette[kind].into();
                for (target, rgb) in self.layers.iter_mut().zip(colors) {
                    *target += Vec3::from_array(rgb.map(f32::from)) * weight;
                }
            }
        }
    }

    /// Round once, after all contributions have been accumulated in the pack's sRGB space.
    fn colors(self) -> Option<BiomeColors> {
        self.palette?;
        let [grass, foliage, water] = self
            .layers
            .map(|v| v.round().as_uvec3().to_array().map(|x| x.min(255) as u8));
        Some(BiomeColors {
            grass,
            foliage,
            water,
        })
    }
}

impl Climate {
    // Altitudes, depth and the snow-line offset use blocks. Slopes use rise over run.
    // Climate and hardness bands use the normalized fields in the regional sampler.
    const EDGE_SCALE: f64 = 19.;
    const PATCH_WEIGHT: f32 = 0.42;
    const JITTER_WEIGHT: f32 = 0.26;
    const DEEP_WATER: Band = Band(18., 38.);
    const REEF_WARMTH: Band = Band(0.30, 0.56);
    const REEF_MIN_DEPTH: Band = Band(1., 5.);
    const REEF_MAX_DEPTH: Band = Band(11., 20.);
    const REEF_SLOPE: Band = Band(0.3, 1.1);
    const ALPINE_HEIGHT: Band = Band(245., 400.);
    const STEEP_SLOPE: Band = Band(0.58, 1.38);
    const COAST_HEIGHT: Band = Band(1., 5.);
    const TROPICAL_WARMTH: Band = Band(0.26, 0.52);
    const DESERT_WARMTH: Band = Band(0.31, 0.52);
    const DESERT_MOISTURE: Band = Band(0.20, 0.36);
    const SNOW_TEMPERATURE: Band = Band(-0.88, -0.66);
    const SATURATION: Band = Band(0.64, 0.9);
    const DRAINING_SLOPE: Band = Band(0.06, 0.35);
    const LOWLAND_HEIGHT: Band = Band(18., 90.);
    const GLACIER_HEIGHT: Band = Band(490., 626.);
    const ICE_TEMPERATURE: Band = Band(-1.09, -0.84);
    const SNOW_LINE_OFFSET: Band = Band(-24., 0.);
    const SWAMP_WARMTH: Band = Band(0.02, 0.30);
    const CANYON_SLOPE: Band = Band(0.27, 0.88);
    const BADLANDS_HARDNESS: Band = Band(0.49, 0.73);
    const TUNDRA_WARMTH: Band = Band(-0.63, -0.37);
    const TUNDRA_MOISTURE: Band = Band(0.28, 0.57);
    const TAIGA_WARMTH: Band = Band(-0.44, -0.22);
    const JUNGLE_MOISTURE: Band = Band(0.61, 0.84);
    const SAVANNA_MOISTURE: Band = Band(0.43, 0.63);
    const FOREST_MOISTURE: Band = Band(0.56, 0.74);
    const MIXED_WOODS_MOISTURE: Band = Band(0.45, 0.60);
    const MEADOW_MOISTURE: Band = Band(0.28, 0.47);

    /// Prefer water, snow and high relief before resolving lowland climate and forest cover.
    pub(super) fn resolve(
        self,
        config: &WorldgenConfig,
        world: I64Vec2,
        surface: TerrainSurface,
    ) -> (Biome, Option<BiomeColors>) {
        // Shared absolute coordinates keep patch boundaries identical on both sides of a tile.
        let patch = noise(config.seed, world.as_dvec2() / Self::EDGE_SCALE, 46);
        let jitter =
            (hash(config.seed, world, 47) >> 40) as f32 / 16_777_216. - 0.5;
        let pick =
            (0.5 + patch * Self::PATCH_WEIGHT + jitter * Self::JITTER_WEIGHT)
                .clamp(0.01, 0.99);
        let mut mix = Transition::builder()
            .palette(config.biome_colors.as_ref())
            .pick(pick)
            .build();
        match surface.water {
            Some((body, level)) => {
                self.water(&mut mix, body, (level - surface.ground) as f32)
            },
            None => self.land(&mut mix, config, surface.ground),
        }
        (mix.selected, mix.colors())
    }

    /// Resolve reef suitability and deep-ocean attenuation without evaluating land habitats.
    fn water(self, mix: &mut Transition<'_>, body: WaterBody, depth: f32) {
        use Biome::*;
        let t = self.temperature;
        match body {
            WaterBody::Ocean => {
                mix.add(DeepOcean, Self::DEEP_WATER.weight(depth));
                mix.add(
                    CoralReef,
                    Self::REEF_WARMTH.weight(t)
                        * Self::REEF_MIN_DEPTH.weight(depth)
                        * (1. - Self::REEF_MAX_DEPTH.weight(depth))
                        * (1. - Self::REEF_SLOPE.weight(self.slope)),
                );
                mix.add(ShallowOcean, 1.);
            },
            WaterBody::Lake => mix.add(Lake, 1.),
            WaterBody::River => mix.add(RiverValley, 1.),
        }
    }

    /// Cover the remaining area in decreasing order of environmental constraints.
    fn land(
        self,
        mix: &mut Transition<'_>,
        config: &WorldgenConfig,
        ground: i32,
    ) {
        use Biome::*;
        let t = self.temperature;
        let m = self.moisture;
        let high = Self::ALPINE_HEIGHT.weight(self.altitude);
        let steep = Self::STEEP_SLOPE.weight(self.slope);
        let coast = if config.sea_level.is_some() {
            1. - Self::COAST_HEIGHT.weight(self.altitude)
        } else {
            0.
        };
        let warmth = Self::TROPICAL_WARMTH.weight(t);
        let arid = Self::DESERT_WARMTH.weight(t)
            * (1. - Self::DESERT_MOISTURE.weight(m));
        let snow = 1. - Self::SNOW_TEMPERATURE.weight(t);
        let wet = Self::SATURATION.weight(m)
            * (1. - Self::DRAINING_SLOPE.weight(self.slope));
        let saturated = wet
            * (1. - Self::LOWLAND_HEIGHT.weight(self.altitude)).max(self.bank);
        mix.add(
            Glacier,
            Self::GLACIER_HEIGHT.weight(self.altitude) * (1. - steep * 0.7),
        );
        mix.add(
            IceCap,
            (1. - Self::ICE_TEMPERATURE.weight(t)) * (1. - steep),
        );
        mix.add(RockyMountain, high * steep);
        // Feather the last 24 blocks before permanent snow, even on warm mountains.
        let snow_line = Self::SNOW_LINE_OFFSET
            .weight(ground.saturating_sub(config.snow_line) as f32);
        mix.add(Snowy, snow.max(snow_line));
        mix.add(Beach, coast * (1. - wet * 0.6));
        mix.add(Swamp, saturated * Self::SWAMP_WARMTH.weight(t));
        mix.add(Wetland, saturated);
        mix.add(RiverValley, self.bank);
        mix.add(AlpineMeadow, high * (1. - steep));
        mix.add(RedCanyon, arid * Self::CANYON_SLOPE.weight(self.slope));
        mix.add(
            Badlands,
            arid * Self::BADLANDS_HARDNESS.weight(self.hardness),
        );
        mix.add(Desert, arid);
        mix.add(
            Tundra,
            (1. - Self::TUNDRA_WARMTH.weight(t))
                * (1. - Self::TUNDRA_MOISTURE.weight(m)),
        );
        mix.add(Taiga, 1. - Self::TAIGA_WARMTH.weight(t));
        mix.add(Rainforest, warmth * Self::JUNGLE_MOISTURE.weight(m));
        mix.add(Savanna, warmth * (1. - Self::SAVANNA_MOISTURE.weight(m)));
        mix.add(Forest, Self::FOREST_MOISTURE.weight(m));
        mix.add(MixedForest, Self::MIXED_WOODS_MOISTURE.weight(m));
        mix.add(Meadow, Self::MEADOW_MOISTURE.weight(m));
        mix.add(Plains, 1.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A single temperature band has no artificial altitude, river or cliff discontinuities.
    fn lowland(moisture: f32) -> Climate {
        Climate::builder()
            .temperature(0.1)
            .moisture(moisture)
            .altitude(82.)
            .slope(0.08)
            .hardness(0.55)
            .bank(0.)
            .build()
    }

    /// Patch noise interleaves neighboring habitats without making the palette flicker.
    #[test]
    fn ecotone_shares_color_and_interleaves_materials() {
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let dry = TerrainSurface {
            ground: 221,
            water: None,
        };
        let mut seen = std::collections::HashSet::new();
        let mut colors = std::collections::HashSet::new();
        for x in -128..128 {
            let (kind, palette) =
                lowland(0.525).resolve(&config, I64Vec2::new(x, 12), dry);
            seen.insert(kind);
            colors.insert(palette.unwrap().grass);
        }
        assert!(
            seen.contains(&Biome::Meadow) && seen.contains(&Biome::MixedForest)
        );
        assert_eq!(colors.len(), 1);
        let profile: Vec<_> = (0..=256)
            .map(|n| {
                let (_, tints) = lowland(n as f32 / 256.).resolve(
                    &config,
                    I64Vec2::ZERO,
                    dry,
                );
                let layers: voxel_chunk::BiomeTints = tints.unwrap().into();
                layers
            })
            .collect();
        assert_ne!(profile.first(), profile.last());
        for (a, b) in profile.iter().zip(profile.iter().skip(1)) {
            for (left, right) in a.iter().flatten().zip(b.iter().flatten()) {
                assert!(
                    left.abs_diff(*right) <= 4,
                    "abrupt palette change {left} to {right}"
                );
            }
        }
    }

    /// An identical warm ocean column has reef habitat in the shallows and open water at depth.
    #[test]
    fn reef_responds_to_depth_and_temperature() {
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let sea = |temperature, depth| {
            let mut climate = lowland(0.6);
            climate.temperature = temperature;
            climate.resolve(
                &config,
                I64Vec2::ZERO,
                TerrainSurface {
                    ground: 139 - depth,
                    water: Some((WaterBody::Ocean, 139)),
                },
            )
        };
        let reef = sea(0.7, 8);
        let deep = sea(0.7, 41);
        assert_eq!(reef.0, Biome::CoralReef);
        assert_eq!(deep.0, Biome::DeepOcean);
        assert_eq!(sea(-0.4, 8).0, Biome::ShallowOcean);
        assert_ne!(reef.1.unwrap().water, deep.1.unwrap().water);
    }
}
