//! Resolve continuous climate into ecological niches after drainage, before placing vegetation.
use super::field::{Band, hash, noise};
use crate::{Biome, TerrainSurface, WaterBody, WorldgenConfig};
use glam::I64Vec2;
use typed_builder::TypedBuilder;

/// Classify habitat once for terrain, vegetation and the replicated biome tile.
#[derive(Clone, Copy, TypedBuilder)]
pub(super) struct Climate {
    pub temperature: f32,
    pub moisture: f32,
    pub altitude: f32,
    /// Regional gradient used to place whole habitats.
    pub slope: f32,
    /// Individual scarps and soil-bearing ledges within that habitat.
    pub face_slope: f32,
    pub hardness: f32,
    pub bank: f32,
}

/// The patch threshold selects one habitat. Material colors belong to the chosen biome.
#[derive(TypedBuilder)]
struct Transition {
    #[builder(default)]
    coverage: f32,
    #[builder(default)]
    selected: Biome,
    pick: f32,
}

impl Transition {
    /// Preserve habitat boundaries while stopping as soon as the ordered weights select a class.
    fn add(&mut self, kind: Biome, fraction: f32) {
        if fraction > 0. && self.coverage < self.pick {
            self.coverage += (1. - self.coverage) * fraction;
            if self.pick <= self.coverage {
                self.selected = kind;
            }
        }
    }
}

impl Climate {
    // Altitudes, depth and the snow-line offset use blocks. Slopes use rise over run.
    // Climate and hardness bands use the normalized fields in the regional sampler.
    // Jitter the shared sites, never the individual block decisions.
    // Revision 14: every block height, depth and slope band is scaled by k=0.6.
    const EDGE_SCALE: f64 = 48.;
    const PATCH_WEIGHT: f32 = 0.42;
    const DEEP_WATER: Band = Band(10.8, 22.8);
    const REEF_WARMTH: Band = Band(0.30, 0.56);
    const REEF_MIN_DEPTH: Band = Band(0.6, 3.);
    const REEF_MAX_DEPTH: Band = Band(6.6, 12.);
    const REEF_SLOPE: Band = Band(0.18, 0.66);
    // Reserve exposed peaks and alpine habitats for the new, lower mountain belts.
    const ALPINE_HEIGHT: Band = Band(81., 126.);
    const STEEP_SLOPE: Band = Band(0.348, 0.828);
    const COAST_HEIGHT: Band = Band(0.6, 3.);
    const TROPICAL_WARMTH: Band = Band(0.26, 0.52);
    const DESERT_WARMTH: Band = Band(0.31, 0.52);
    const DESERT_MOISTURE: Band = Band(0.20, 0.36);
    const SNOW_TEMPERATURE: Band = Band(-0.88, -0.66);
    const SATURATION: Band = Band(0.64, 0.9);
    const DRAINING_SLOPE: Band = Band(0.036, 0.21);
    // Habitat eligibility uses the actual post-erosion height and slope.
    const PLAIN_SLOPE: Band = Band(0.036, 0.132);
    const PLAIN_HEIGHT: Band = Band(24., 54.);
    const PLAIN_COVERAGE: f32 = 0.74;
    const LOWLAND_HEIGHT: Band = Band(10.8, 54.);
    const GLACIER_HEIGHT: Band = Band(190.8, 234.);
    const ICE_TEMPERATURE: Band = Band(-1.09, -0.84);
    const SNOW_LINE_OFFSET: Band = Band(-14.4, 0.);
    const SWAMP_WARMTH: Band = Band(0.02, 0.30);
    const CANYON_SLOPE: Band = Band(0.162, 0.528);
    const BADLANDS_HARDNESS: Band = Band(0.49, 0.73);
    const TUNDRA_WARMTH: Band = Band(-0.63, -0.37);
    const TUNDRA_MOISTURE: Band = Band(0.28, 0.57);
    const TAIGA_WARMTH: Band = Band(-0.44, -0.22);
    const JUNGLE_MOISTURE: Band = Band(0.61, 0.84);
    const SAVANNA_MOISTURE: Band = Band(0.43, 0.63);
    const FOREST_MOISTURE: Band = Band(0.56, 0.74);
    const MIXED_WOODS_MOISTURE: Band = Band(0.45, 0.60);
    const MEADOW_MOISTURE: Band = Band(0.28, 0.47);

    /// Pick the nearest of four land sites. Moving each site by at most one
    /// block breaks up grid lines while leaving a connected core to every patch.
    /// Return the unshifted anchor so climate samples are shared across tile seams.
    pub(super) fn land_site(seed: i32, world: I64Vec2) -> I64Vec2 {
        let spacing = I64Vec2::splat(super::SITE_SPACING);
        let base = world.div_euclid(spacing);
        // Classify a 2x2 patch at its center, in half-block units. This removes
        // single-cell tips at Voronoi junctions, including at negative coordinates.
        let center = world.div_euclid(I64Vec2::splat(2)) * 4 + I64Vec2::ONE;
        let mut best = (i64::MAX, I64Vec2::ZERO);
        for offset in [I64Vec2::ZERO, I64Vec2::X, I64Vec2::Y, I64Vec2::ONE] {
            let key = base + offset;
            let bits = hash(seed, key, 47);
            let shift = I64Vec2::new(
                (bits % 3) as i64 - 1,
                ((bits >> 8) % 3) as i64 - 1,
            );
            let anchor = key * spacing;
            let distance = (center - (anchor + shift) * 2).length_squared();
            if distance < best.0 {
                best = (distance, anchor);
            }
        }
        best.1
    }

    /// Prefer water, snow and high relief before resolving lowland climate and forest cover.
    pub(super) fn resolve(
        self,
        config: &WorldgenConfig,
        world: I64Vec2,
        surface: TerrainSurface,
    ) -> Biome {
        // Shared absolute coordinates keep patch boundaries identical on both sides of a tile.
        let patch = noise(config.seed, world.as_dvec2() / Self::EDGE_SCALE, 46);
        let pick = (0.5 + patch * Self::PATCH_WEIGHT).clamp(0.01, 0.99);
        let mut mix = Transition::builder().pick(pick).build();
        match surface.water {
            Some((body, level)) => {
                self.water(&mut mix, body, (level - surface.ground) as f32)
            },
            None => self.land(&mut mix, config, surface.ground),
        }
        mix.selected
    }

    /// Resolve reef suitability and deep-ocean attenuation without evaluating land habitats.
    fn water(self, mix: &mut Transition, body: WaterBody, depth: f32) {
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
    fn land(self, mix: &mut Transition, config: &WorldgenConfig, ground: i32) {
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
        // Favor open grassland on dry, gentle lowlands, leaving riparian and
        // cold habitats intact. Steep uplands must not be labeled as plains.
        let gentle = 1. - Self::PLAIN_SLOPE.weight(self.slope);
        let low = 1. - Self::PLAIN_HEIGHT.weight(self.altitude);
        mix.add(
            Plains,
            low * gentle
                * (1. - Self::FOREST_MOISTURE.weight(m))
                * Self::PLAIN_COVERAGE,
        );
        mix.add(Forest, Self::FOREST_MOISTURE.weight(m));
        mix.add(MixedForest, Self::MIXED_WOODS_MOISTURE.weight(m));
        mix.add(Meadow, Self::MEADOW_MOISTURE.weight(m));
        mix.add(Plains, gentle * low);
        mix.add(Meadow, 1.);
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
            .face_slope(0.08)
            .hardness(0.55)
            .bank(0.)
            .build()
    }

    /// Patch noise still interleaves neighboring habitats even without color blending.
    #[test]
    fn ecotone_interleaves_materials() {
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let dry = TerrainSurface {
            ground: 221,
            water: None,
        };
        let seen: std::collections::HashSet<_> = (-128..128)
            .map(|x| lowland(0.525).resolve(&config, I64Vec2::new(x, 12), dry))
            .collect();
        assert!(
            seen.contains(&Biome::Meadow) && seen.contains(&Biome::MixedForest)
        );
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
        assert_eq!(reef, Biome::CoralReef);
        assert_eq!(deep, Biome::DeepOcean);
        assert_eq!(sea(-0.4, 8), Biome::ShallowOcean);
        // Color selection follows the resolved class, independently of climate weights.
        let palette = config.biome_colors.unwrap();
        assert_ne!(palette[reef].water, palette[deep].water);
    }
}
