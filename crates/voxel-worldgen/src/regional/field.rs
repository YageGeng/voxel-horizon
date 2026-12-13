//! Coordinate-addressed uplift, rock strength and climate, with no finite map normalization.
use crate::WorldgenConfig;
use glam::{DVec2, I64Vec2, Vec2};
use typed_builder::TypedBuilder;

/// Bedrock response and forcing remain fixed through one erosion solve.
#[derive(Clone, Copy, TypedBuilder)]
pub(super) struct Geology {
    pub altitude: f32,
    pub uplift: f32,
    pub hardness: f32,
    pub rain: f32,
    pub conductance: f32,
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
fn relief(seed: i32, p: DVec2, salt: u64) -> f32 {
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
        let chaos = (0.49
            + relief(seed, scale * 1.32 + DVec2::new(7.7, 12.3), 11))
        .clamp(0., 1.);
        // Fold the uplift field at a second scale before drainage. Erosion
        // should see the foothills that divert tributaries, not just the final shading.
        let fault = DVec2::new(
            f64::from(noise(seed, ridge * 2.2, 23)),
            f64::from(noise(seed, ridge * 2.2, 24)),
        );
        let folds = 1. - relief(seed, ridge + fault * 0.17, 17).abs().min(1.);
        // Disabling the mountain field removes both uplift and foothills from flat packs.
        let uplift = if config.mountain_frequency == 0. {
            0.
        } else {
            chaos
                * chaos
                * folds
                * folds
                * ((continent + 0.2) * 3.).clamp(0., 1.)
        };
        let hardness =
            (0.5 + noise(seed, ridge * 2.7, 20) * 0.65).clamp(0., 1.);
        let rain = (1.
            + noise(seed, world * f64::from(config.biome_frequency), 21))
        .max(0.15);
        let base = config.spline_height(continent);
        let foothills =
            relief(seed, ridge * 4.8, 25) * (19. + uplift.sqrt() * 51.);
        let altitude = base + uplift * (480. + hardness * 340.) + foothills;
        // Sub-grid rock fractures break equal grades on broad hillsides. The
        // multiplier is positive, so a channel still follows a descending spill.
        let fracture =
            (hash(seed, world.as_i64vec2(), 22) >> 40) as f32 / 16_777_216.;
        Self::builder()
            .conductance(0.62 + 0.76 * fracture)
            .altitude(altitude)
            .hardness(hardness)
            .uplift(uplift * 1.1)
            .rain(rain)
            .build()
    }
}
