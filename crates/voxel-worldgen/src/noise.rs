//! Seeded noise fields used by the generator.

use fastnoise_lite::{FastNoiseLite, FractalType, NoiseType};
use typed_builder::TypedBuilder;

use crate::WorldgenConfig;

/// Every noise field, each with its own derived seed.
#[derive(TypedBuilder)]
pub(crate) struct TerrainNoise {
    continent: FastNoiseLite,
    detail: FastNoiseLite,
    warp: FastNoiseLite,
    mountain: FastNoiseLite,
    temperature: FastNoiseLite,
    humidity: FastNoiseLite,
    sediment: FastNoiseLite,
    meadow: FastNoiseLite,
    meadow_stands: FastNoiseLite,
    edge: FastNoiseLite,
    pub(crate) cave_a: FastNoiseLite,
    pub(crate) cave_b: FastNoiseLite,
}

impl TerrainNoise {
    // Validation uses these same octave counts to bound the last lattice sample.
    pub(super) const CONTINENT_OCTAVES: i32 = 4;
    pub(super) const DETAIL_OCTAVES: i32 = 3;
    pub(super) const MOUNTAIN_OCTAVES: i32 = 4;
    pub(super) const BIOME_OCTAVES: i32 = 2;
    pub(super) const DETAIL_WARP_DISTANCE: f32 = 20.0;
    /// Biome-edge noise: patches of a dozen or so blocks, well inside the lattice limit.
    const EDGE_FREQUENCY: f32 = 0.06;

    /// Creates an OpenSimplex2 fractal noise.
    fn fractal(
        seed: i32,
        frequency: f32,
        kind: FractalType,
        octaves: i32,
    ) -> FastNoiseLite {
        // FastNoiseLite 1.1.1 increments the seed after every fractal octave.
        // Its 2D OpenSimplex2 gradient uses bits 1..=7 and 16..=22 of the
        // multiplied hash. Flipping the seed's sign bit preserves those bits
        // for every octave while allowing the increments in checked builds.
        let seed = if matches!(kind, FractalType::FBm | FractalType::Ridged)
            && seed.checked_add(octaves).is_none()
        {
            seed ^ i32::MIN
        } else {
            seed
        };
        let mut n = FastNoiseLite::with_seed(seed);
        n.set_noise_type(Some(NoiseType::OpenSimplex2));
        n.set_frequency(Some(frequency));
        n.set_fractal_type(Some(kind));
        n.set_fractal_octaves(Some(octaves));
        n
    }

    /// Builds all fields from the config; seeds are `seed + k`.
    pub(crate) fn new(config: &WorldgenConfig) -> Self {
        let s = config.seed;
        let mut warp = Self::fractal(
            s.wrapping_add(2),
            config.detail_frequency,
            FractalType::None,
            1,
        );
        warp.set_domain_warp_amp(Some(Self::DETAIL_WARP_DISTANCE));
        let field = |offset: i32, frequency: f32, kind, octaves| {
            Self::fractal(s.wrapping_add(offset), frequency, kind, octaves)
        };
        Self::builder()
            .continent(field(
                0,
                config.continent_frequency,
                FractalType::FBm,
                Self::CONTINENT_OCTAVES,
            ))
            .detail(field(
                1,
                config.detail_frequency,
                FractalType::FBm,
                Self::DETAIL_OCTAVES,
            ))
            .warp(warp)
            .mountain(field(
                3,
                config.mountain_frequency,
                FractalType::Ridged,
                Self::MOUNTAIN_OCTAVES,
            ))
            .temperature(field(
                4,
                config.biome_frequency,
                FractalType::FBm,
                Self::BIOME_OCTAVES,
            ))
            .humidity(field(
                5,
                config.biome_frequency,
                FractalType::FBm,
                Self::BIOME_OCTAVES,
            ))
            .cave_a(field(6, config.cave_frequency, FractalType::None, 1))
            .cave_b(field(7, config.cave_frequency, FractalType::None, 1))
            .sediment(field(8, 0.045, FractalType::None, 1))
            .meadow(field(9, 0.035, FractalType::None, 1))
            .edge(field(10, Self::EDGE_FREQUENCY, FractalType::FBm, 2))
            .meadow_stands(field(11, 0.065, FractalType::None, 1))
            .build()
    }

    /// Continent noise in about `-1..=1`.
    pub(crate) fn continent(&self, x: f32, z: f32) -> f32 {
        self.continent.get_noise_2d(x, z)
    }

    /// Domain-warped surface detail in about `-1..=1`.
    pub(crate) fn detail(&self, x: f32, z: f32) -> f32 {
        let (wx, wz) = self.warp.domain_warp_2d(x, z);
        self.detail.get_noise_2d(wx, wz)
    }

    /// Ridged mountain noise in about `-1..=1`.
    pub(crate) fn mountain(&self, x: f32, z: f32) -> f32 {
        self.mountain.get_noise_2d(x, z)
    }

    /// Temperature in about `-1..=1`.
    pub(crate) fn temperature(&self, x: f32, z: f32) -> f32 {
        self.temperature.get_noise_2d(x, z)
    }

    /// Humidity in about `-1..=1`.
    pub(crate) fn humidity(&self, x: f32, z: f32) -> f32 {
        self.humidity.get_noise_2d(x, z)
    }

    /// Biome-edge noise in `-1..=1`, interleaving surfaces where biomes meet.
    pub(crate) fn edge(&self, x: i32, z: i32) -> f32 {
        self.edge.get_noise_2d(x as f32, z as f32).clamp(-1., 1.)
    }

    /// Varies ground vegetation over several neighboring columns with a seed independent of trees.
    pub(crate) fn meadow(&self, x: i32, z: i32) -> f32 {
        let [x, z] = [x, z].map(Self::fold);
        self.meadow.get_noise_2d(x as f32, z as f32)
    }

    /// Selects local plant communities independently of the broader clearings and grass cover.
    pub(crate) fn meadow_stands(&self, x: i32, z: i32) -> f32 {
        let [x, z] = [x, z].map(Self::fold);
        self.meadow_stands.get_noise_2d(x as f32, z as f32)
    }

    /// Mirrors the grassland noise fields' inputs before f32 loses block-scale detail.
    fn fold(world: i32) -> i32 {
        const RADIUS: i64 = 1 << 20;
        // The central interval maps identically. Neighboring intervals share their endpoint,
        // so patches continue through folds. Only the fields repeat every 4 * RADIUS blocks;
        // individual plants and reserved sites still use the original world coordinates.
        let phase = (i64::from(world) + RADIUS).rem_euclid(4 * RADIUS);
        (RADIUS - (phase - 2 * RADIUS).abs()) as i32
    }

    /// Samples one octave at world coordinates so nearby columns share deposits.
    pub(crate) fn sediment(&self, x: i32, z: i32) -> f32 {
        self.sediment.get_noise_2d(x as f32, z as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_block::FromJson;

    /// Adjacent world columns must stay adjacent in the folded fields even at a fold or wrap.
    #[test]
    fn meadow_noise_stays_continuous_at_folds_and_world_edges() {
        let radius = 1 << 20;
        for origin in [
            i32::MIN,
            -4 * radius - 1,
            -3 * radius - 1,
            -radius - 1,
            radius - 1,
            3 * radius - 1,
            4 * radius - 1,
            i32::MAX - 2,
        ] {
            let [left, center, right] =
                [origin, origin + 1, origin + 2].map(TerrainNoise::fold);
            assert_eq!(
                (left.abs_diff(center), center.abs_diff(right)),
                (1, 1),
                "{origin}"
            );
        }
    }

    /// Both signs at the accepted frequency limits cover the outer halo and opposite corners.
    #[test]
    fn signed_frequency_limits_sample_world_edges() {
        let mut config = WorldgenConfig::from_json(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        config.seed = 20_261_128;
        // These settings put the last octave of each field near the i32 lattice limit.
        for sign in [-1.0, 0.0, 1.0] {
            config.continent_frequency = sign * 0.072_168_715;
            config.mountain_frequency = sign * 0.072_168_715;
            config.detail_frequency = sign * 0.144_337_43;
            config.biome_frequency = sign * 0.288_674_86;
            config.cave_frequency = sign * 0.749_999_2;
            config.validate_frequencies().unwrap();
            let noise = TerrainNoise::new(&config);
            let edge = (i64::from(i32::MAX) + 1) as f32;
            for x in [-edge, edge] {
                for z in [-edge, edge] {
                    for y in [
                        voxel_chunk::ChunkPos::MIN_Y,
                        voxel_chunk::ChunkPos::MAX_Y,
                    ]
                    .map(|cy| (cy * voxel_chunk::Chunk::SIZE) as f32)
                    {
                        let samples = [
                            noise.continent(x, z),
                            noise.detail(x, z),
                            noise.mountain(x, z),
                            noise.temperature(x, z),
                            noise.humidity(x, z),
                            noise.cave_a.get_noise_3d(x, y, z),
                            noise.cave_b.get_noise_3d(x, y, z),
                        ];
                        assert!(
                            samples.iter().all(|v| (-1.01..=1.01).contains(v))
                        );
                    }
                }
            }
        }
    }

    /// High octave seeds retain the original release samples in checked builds.
    #[test]
    fn extreme_seeds_keep_noise_samples() {
        let mut config = WorldgenConfig::from_json(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        config.continent_frequency = 0.002;
        config.detail_frequency = 0.02;
        config.mountain_frequency = 0.006;
        config.biome_frequency = 0.0015;
        config.cave_frequency = 0.03;
        for (seed, expected) in [
            (
                i32::MAX,
                [
                    0xbf1267dc, 0x3f0e68d1, 0x3ec9f250, 0x3d84fd38, 0x3f06cec1,
                    0xbea6b8a1, 0x3e98673e,
                ],
            ),
            (
                i32::MAX - 4,
                [
                    0xbe0012e5, 0xbdf2b781, 0x3dcedfb8, 0xbf3841c3, 0xbee54746,
                    0xbe9f4ce2, 0xbea130bb,
                ],
            ),
            (
                i32::MIN,
                [
                    0xbedfb9c5, 0xbc77de68, 0x3dd78e8c, 0x3f06cec1, 0xbe6ec380,
                    0x3e98673e, 0x3f68072a,
                ],
            ),
        ] {
            config.seed = seed;
            let noise = TerrainNoise::new(&config);
            let (x, y, z) = (123., -17., -54.);
            // Bit patterns recorded with FastNoiseLite 1.1.1 using wrapping overflow.
            let samples = [
                noise.continent(x, z),
                noise.detail(x, z),
                noise.mountain(x, z),
                noise.temperature(x, z),
                noise.humidity(x, z),
                noise.cave_a.get_noise_3d(x, y, z),
                noise.cave_b.get_noise_3d(x, y, z),
            ];
            assert_eq!(samples.map(f32::to_bits), expected, "seed {seed}");
        }
    }
}
