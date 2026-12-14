//! Coordinate-addressed uplift, rock strength and climate, with no finite map normalization.
use crate::WorldgenConfig;
use glam::{DVec2, I64Vec2, Vec2};
use typed_builder::TypedBuilder;

/// A smooth transition from zero to full coverage in the sampled physical quantity.
#[derive(Clone, Copy)]
pub(super) struct Band(pub f32, pub f32);

impl Band {
    /// Keep both endpoints flat so a neighboring band never introduces a slope discontinuity.
    #[inline]
    pub(super) fn weight(self, value: f32) -> f32 {
        let t = ((value - self.0) / (self.1 - self.0)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

/// Bedrock response and forcing remain fixed through one erosion solve.
#[derive(Clone, Copy, TypedBuilder)]
pub(super) struct Geology {
    pub altitude: f32,
    pub uplift: f32,
    pub hardness: f32,
    pub rain: f32,
    pub conductance: f32,
}

/// Take the high 24 bits as an exactly representable value in [0, 1).
pub(super) fn unit(bits: u64) -> f32 {
    (bits >> 40) as f32 / 16_777_216.
}

/// Mix both full signed lattice coordinates. The sample halo may extend beyond i32.
pub(super) fn hash(seed: i32, p: I64Vec2, channel: u64) -> u64 {
    let mut bits = (p.x.cast_unsigned().wrapping_mul(0x9e3779b185ebca87)
        ^ p.y.cast_unsigned().wrapping_mul(0xc2b2ae3d27d4eb4f))
    .wrapping_add(channel.wrapping_mul(0x165667b19e3779f9))
        ^ u64::from(seed.cast_unsigned());
    bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
    bits ^ (bits >> 31)
}

/// Sample a smooth gradient field without ever narrowing an absolute world position to f32.
pub(super) fn noise(seed: i32, p: DVec2, channel: u64) -> f32 {
    let lattice = p.floor();
    let base = lattice.as_i64vec2();
    let t = (p - lattice).as_vec2();
    let fade = t * t * t * (t * (t * 6. - Vec2::splat(15.)) + Vec2::splat(10.));
    let corner = |dx: i64, dz: i64| {
        let k = hash(seed, base + I64Vec2::new(dx, dz), channel);
        let x = t.x - dx as f32;
        let z = t.y - dz as f32;
        let x = if k & 1 == 0 { x } else { -x };
        let z = if k & 2 == 0 { z } else { -z };
        match k & 12 {
            0 => x,
            4 => z,
            _ => (x + z) * std::f32::consts::FRAC_1_SQRT_2,
        }
    };
    let row = |z| {
        let a = corner(0, z);
        a + (corner(1, z) - a) * fade.x
    };
    let a = row(0);
    (a + (row(1) - a) * fade.y) * 1.45
}

/// Combine three decorrelated octaves while retaining broad mountain shoulders.
pub(super) fn relief(seed: i32, p: DVec2, salt: u64) -> f32 {
    let q = DVec2::new(1.6 * p.x + 1.2 * p.y, 1.6 * p.y - 1.2 * p.x);
    noise(seed, p, salt) * 0.68
        + noise(seed, q, salt + 1) * 0.32
        + noise(seed, p * 4., salt + 2) * 0.15
}

impl Geology {
    /// Independent continental, roughness and uplift fields replace global altitude ranks.
    pub(super) fn sample(config: &WorldgenConfig, world: DVec2) -> Self {
        let seed = config.seed;
        let scale = world * f64::from(config.continent_frequency);
        let warp = DVec2::new(
            f64::from(noise(seed, scale * 2.1, 1)),
            f64::from(noise(seed, scale * 2.1, 2)),
        );
        let continent = relief(seed, scale + warp * 0.16, 5);
        let ridge = world * f64::from(config.mountain_frequency) + warp * 0.26;
        let hardness =
            (0.5 + noise(seed, ridge * 2.7, 20) * 0.65).clamp(0., 1.);
        // Establish the broad landform before the erosion solve so channels and
        // lakes respond to the same gradient the player sees.
        let (rise, uplift) = if config.mountain_frequency == 0. {
            (0., 0.)
        } else {
            Self::landform(seed, scale, ridge, continent, hardness)
        };
        let rain = (1.
            + noise(seed, world * f64::from(config.biome_frequency), 21))
        .max(0.15);
        let altitude = config.spline_height(continent) + rise;
        // Sub-grid rock fractures break equal grades on broad hillsides. The
        // multiplier is positive, so a channel still follows a descending spill.
        let fracture = unit(hash(seed, world.as_i64vec2(), 22));
        Self::builder()
            .conductance(0.62 + 0.76 * fracture)
            .altitude(altitude)
            .hardness(hardness)
            .uplift(uplift * 1.1)
            .rain(rain)
            .build()
    }
}
