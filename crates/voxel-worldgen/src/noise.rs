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
    pub(crate) cave_a: FastNoiseLite,
    pub(crate) cave_b: FastNoiseLite,
}

impl TerrainNoise {
    /// Creates an OpenSimplex2 fractal noise.
    fn fractal(
        seed: i32,
        frequency: f32,
        kind: FractalType,
        octaves: i32,
    ) -> FastNoiseLite {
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
        warp.set_domain_warp_amp(Some(20.0));
        let field = |offset: i32, frequency: f32, kind, octaves| {
            Self::fractal(s.wrapping_add(offset), frequency, kind, octaves)
        };
        Self::builder()
            .continent(field(
                0,
                config.continent_frequency,
                FractalType::FBm,
                4,
            ))
            .detail(field(1, config.detail_frequency, FractalType::FBm, 3))
            .warp(warp)
            .mountain(field(
                3,
                config.mountain_frequency,
                FractalType::Ridged,
                4,
            ))
            .temperature(field(4, config.biome_frequency, FractalType::FBm, 2))
            .humidity(field(5, config.biome_frequency, FractalType::FBm, 2))
            .cave_a(field(6, config.cave_frequency, FractalType::None, 1))
            .cave_b(field(7, config.cave_frequency, FractalType::None, 1))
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
}
