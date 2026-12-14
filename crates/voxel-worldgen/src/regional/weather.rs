//! A forecast depends on the absolute cell, solar epoch and seed. It never
//! prepares a terrain tile or forces a world-sized humidity map into memory.
use super::field::{hash, noise};
use crate::WorldgenConfig;
use glam::{DVec2, I64Vec2, IVec2, Vec2};
use voxel_chunk::Chunk;
use voxel_core::{
    Lightning, TICKS_PER_SECOND, Weather, WeatherCell, WeatherKey,
};

/// The stationary humidity is shared by both forecasts for this cell.
struct AirMass {
    seed: i32,
    point: DVec2,
    humidity: f32,
}

impl WorldgenConfig {
    /// Baseline rainfall before local heat and watershed runoff modify topsoil moisture.
    pub(super) fn humidity(&self, world: DVec2) -> f32 {
        let climate = world * f64::from(self.biome_frequency);
        0.44 + noise(self.seed, climate * 1.43, 41) * 0.61
    }

    /// Average the same moisture field as the biome sampler over the sixteen by
    /// sixteen chunk centers. Retain i64 coordinates beyond the final playable cell.
    pub fn forecast(&self, cell: IVec2, start: u64) -> WeatherCell {
        self.forecast_with(cell, start, [None; 2])
    }

    /// Apply any short-lived regional weather before testing for lightning. The
    /// second endpoint may return to the natural forecast or an older active zone.
    pub fn forecast_with(
        &self,
        cell: IVec2,
        start: u64,
        endpoints: [Option<Weather>; 2],
    ) -> WeatherCell {
        const N: i32 = WeatherKey::SIZE / Chunk::SIZE;
        let corner = cell.as_i64vec2() * i64::from(WeatherKey::SIZE);
        let [now, next] = endpoints;
        // Fully overridden cells do not need the 256 climate samples.
        let climate = || {
            let mut total = 0.;
            for z in 0..N {
                for x in 0..N {
                    let p = IVec2::new(x, z) * Chunk::SIZE + Chunk::SIZE / 2;
                    total += self
                        .humidity((corner + p.as_i64vec2()).as_dvec2())
                        .clamp(0., 1.);
                }
            }
            AirMass {
                seed: self.seed,
                point: corner.as_dvec2() + f64::from(WeatherKey::SIZE) * 0.5,
                humidity: (total / (N * N) as f32).powf(0.2),
            }
        };
        let (now, next) = if let (Some(a), Some(b)) = (now, next) {
            (a, b)
        } else {
            let air = climate();
            (
                now.unwrap_or_else(|| air.sample(start)),
                next.unwrap_or_else(|| {
                    air.sample(start.saturating_add(WeatherKey::INTERVAL))
                }),
            )
        };
        // About 0.0015 strikes per wet cell per second. Keep the flash clear of
        // both epoch edges so it can finish before the next forecast is installed.
        let bits = hash(self.seed, cell.as_i64vec2(), start ^ 0x50e9dbe1);
        let strike = if now.rain > 0.2 && now.cloud > 0.15 && bits % 10_000 < 75
        {
            let size = u64::from(WeatherKey::SIZE as u32);
            let location = corner
                + I64Vec2::new(
                    ((bits >> 16) % size) as i64,
                    ((bits >> 27) % size) as i64,
                );
            let delay = u64::from(TICKS_PER_SECOND)
                + (bits >> 40) % (3 * u64::from(TICKS_PER_SECOND));
            match (i32::try_from(location.x), i32::try_from(location.y)) {
                (Ok(x), Ok(z)) => Some(Lightning {
                    tick: start.saturating_add(delay),
                    point: [x, z],
                }),
                _ => None,
            }
        } else {
            None
        };
        WeatherCell {
            now: now.into(),
            next: next.into(),
            strike,
        }
    }
}

impl AirMass {
    /// Interpolating decorrelated planes supplies a continuous third dimension
    /// without narrowing large world coordinates to single precision.
    fn field(&self, p: DVec2, time: f64, channel: u64) -> f32 {
        #[expect(
            clippy::cast_sign_loss,
            reason = "Absolute simulation time is nonnegative."
        )]
        let plane = (time.floor() as u64).wrapping_mul(5).wrapping_add(channel);
        let t = time.fract() as f32;
        let start = noise(self.seed, p, plane);
        let end = noise(self.seed, p, plane.wrapping_add(5));
        (start + (end - start) * t * t * (3. - 2. * t)) * 1.22
    }

    /// Two pressure scales govern the larger cloud regions and narrower rain
    /// bands. Wind responds cubically to gusts, including reversals at high pressure.
    fn sample(&self, tick: u64) -> Weather {
        let time = voxel_core::solar_seconds(tick as f64);
        let p = self.point + time * Weather::ADVECTION;
        let broad = self.field(p / 30_000., time / 250_000., 431);
        let local = self.field(p / 7_500., time / 62_500., 432);
        let pressure = (1. + 0.5 * (broad + 0.5 * local)).clamp(0., 1.) + 0.55
            - 0.6 * self.humidity;
        let low = 1. - pressure;
        let wind = Vec2::new(
            self.field(p / 7_500., time / 100_000., 433),
            self.field(p / 7_500. + 1., time / 100_000. + 1., 433),
        );
        Weather {
            cloud: (4. * low.max(0.).powi(2)).min(1.),
            rain: ((low - 0.25).max(0.) * self.humidity * 2.5)
                .powf(0.75)
                .min(1.),
            wind: wind * wind * wind * (200. * low),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_core::{WeatherGrid, WeatherKind};

    /// The two final lake shots straddle a natural discharge. Moving the window
    /// across the neighboring cell must neither move nor duplicate that stroke.
    #[test]
    fn lake_discharge_survives_streaming_but_respects_a_clear_zone() {
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let eye = IVec2::new(-1048, 670);
        let expected = Lightning {
            point: [-1100, 715],
            tick: 4_060_695,
        };
        for (camera, tick) in [
            (eye, expected.tick - 9),
            (eye + IVec2::X * 32, expected.tick + 1),
        ] {
            let key = WeatherKey::at(camera, tick);
            let grid = WeatherGrid::gather(key, |cell| {
                config.forecast(cell, key.start)
            });
            assert_eq!(
                grid.strikes().filter(|&strike| strike == expected).count(),
                1
            );
            assert!(grid.sample(eye.as_dvec2(), tick as f64).rain > 0.4);
            let clear = WeatherGrid::gather(key, |cell| {
                config.forecast_with(
                    cell,
                    key.start,
                    [Some(WeatherKind::Clear.into()); 2],
                )
            });
            assert!(clear.strikes().next().is_none());
            assert_eq!(
                clear.sample(eye.as_dvec2(), tick as f64).kind(),
                WeatherKind::Clear
            );
        }
    }

    /// Quantized endpoints must agree exactly when the following interval starts,
    /// even at the signed coordinate limits. A day boundary never restarts a front.
    #[test]
    fn streamed_weather_is_seeded_continuous_and_has_all_categories() {
        let mut config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let mut counts = [0_u32; 4];
        let mut strikes = 0;
        let start = 54_000 - WeatherKey::INTERVAL;
        for i in -63..=63 {
            for j in -63..=63 {
                let cell = IVec2::new(i * 63, j * 153);
                let result = config.forecast(cell, start);
                let local = Weather::from(result.now);
                counts[local.kind() as usize] += 1;
                if let Some(strike) = result.strike {
                    assert!(local.rain >= 0.19 && local.cloud >= 0.14);
                    assert_eq!(
                        WeatherKey::at(
                            IVec2::from_array(strike.point),
                            strike.tick
                        ),
                        WeatherKey {
                            center: cell.to_array(),
                            start
                        }
                    );
                    assert_eq!(result, config.forecast(cell, start));
                    strikes += 1;
                }
            }
        }
        assert!(
            counts[WeatherKind::Clear as usize]
                > counts[WeatherKind::Storm as usize]
        );
        assert!(counts.into_iter().all(|n| n > 0), "{counts:?}");
        assert!(strikes > 0, "expected thunder across a large wet area");
        let mut varied = false;
        for v in [i32::MIN, -1, 0, i32::MAX] {
            let cell = IVec2::splat(v.div_euclid(WeatherKey::SIZE));
            let first = config.forecast(cell, start);
            assert_eq!(
                first.next,
                config.forecast(cell, start + WeatherKey::INTERVAL).now
            );
            config.seed ^= 1;
            varied |= first != config.forecast(cell, start);
            config.seed ^= 1;
        }
        assert!(varied);
    }
}
